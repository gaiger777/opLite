// 다른 클러스터로 옮기기(계획 90-9 — 설계 §7.6): VM 옮기기의 "다른 클러스터" 쪽 — 칸이 4개를 넘어 옆 서랍(`CreateSheet`)이다.
// 원격 → 방식(라이브·꺼서) → 노드 → 폴더 → 풀·네트워크·보안 그룹 맵 → 서버 미리 보기(`dry_run` — 막힘·경고, 같은 저장소·L2 칩)
// → 대역폭 → 시작. 라이브가 QEMU 판·CPU·가속기로 막히면 꺼서 옮기기를 권한다. 옮기기 대화상자(`vms/VmMigrateDialog`)가 늦게 받는다.
import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { type ReactNode, type RefObject, useState } from "react";
import { useTranslation } from "react-i18next";

import { ApiError, call, useApi } from "@/api/client";
import { useList } from "@/api/live";
import type { Folder, Network, SecurityGroup, StoragePool, Task, Vm } from "@/api/types";
import { useVmCan } from "@/auth/usePermissions";
import { CreateSheet } from "@/components/CreateSheet";
import { Field } from "@/components/Field";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { useFleet } from "@/fleet/FleetPage";
import {
  blockCode,
  defaultMap,
  type FleetMigratePreview,
  type FleetMigrateRequest,
  L2_TONE,
  mapBody,
  type MoveMode,
  moveTargets,
  suggestCold,
} from "@/fleet/model";
import { folderPath, folderTree } from "@/folders/folders";
import { errorMessage } from "@/i18n/errors";
import { formatBytes } from "@/lib/format";
import { useDebounced } from "@/lib/useDebounced";
import { proxy } from "@/remotes/remotes";
import { stateHint } from "@/stateHints/stateHint";
import { trackTask } from "@/tasks/tasks";
import { isConfidential } from "@/vms/confidential";

/** 원격의 목록 하나(중계로 읽음) */
function useRemoteList<T>(remote: string, path: string) {
  return useQuery({
    queryKey: ["fleet-move-remote", remote, path],
    queryFn: ({ signal }) =>
      proxy<{ items: T[] }>(remote, "GET", path, signal).then((list) => list.items),
    enabled: remote !== "",
    staleTime: 30_000,
  });
}

const uniq = (xs: readonly string[]) => [...new Set(xs)].sort();

/** 옮길 VM의 원본 풀·네트워크·보안 그룹 이름(맵의 왼쪽) */
export function moveSources(vm: Vm, volumes: readonly { name: string; spec: { pool: string } }[]) {
  const nics = vm.spec.nics ?? [];
  return {
    pools: uniq(
      (vm.spec.disks ?? []).flatMap((d) => {
        const pool = volumes.find((v) => v.name === d.volume)?.spec.pool;
        return pool ? [pool] : [];
      }),
    ),
    networks: uniq(nics.map((n) => n.network)),
    groups: uniq(nics.flatMap((n) => n.security_groups ?? [])),
  };
}

export function FleetMoveSheet({
  vm,
  where,
  initialRemote,
  initialMode,
  onClose,
  returnFocus,
}: {
  vm: Vm;
  /** 위의 "이 클러스터 / 다른 클러스터" 고르기 */
  where?: ReactNode;
  initialRemote?: string;
  initialMode?: MoveMode;
  onClose(): void;
  returnFocus?: RefObject<HTMLElement | null>;
}) {
  const api = useApi();
  const { t } = useTranslation();
  const can = useVmCan(vm);
  const running = vm.status.phase === "running" && vm.spec.power === "running";
  // 기밀 VM(계획 106)은 라이브로 옮기지 않는다 — 꺼서 옮기기만
  const confidential = isConfidential(vm);
  const fleet = useFleet();
  const targets = moveTargets(fleet.data?.clusters ?? []);
  const [remote, setRemote] = useState(initialRemote ?? "");
  const target = targets.find((x) => x.remote === remote && x.blocked === null);
  const [mode, setMode] = useState<MoveMode>(
    initialMode ?? (running && !confidential ? "live" : "cold"),
  );
  const live = mode === "live" && running && !confidential;
  const [node, setNode] = useState("");
  const [folder, setFolder] = useState("");
  const [bandwidth, setBandwidth] = useState("");
  const [start, setStart] = useState(running);
  const [newIps, setNewIps] = useState(false);
  const volumes = useList("volume");
  const sources = moveSources(vm, volumes.data ?? []);
  const name = target?.remote ?? "";
  const pools = useRemoteList<StoragePool>(name, "/storage-pools");
  const networks = useRemoteList<Network>(name, "/networks");
  const groups = useRemoteList<SecurityGroup>(name, "/security-groups");
  const folders = useRemoteList<Folder>(name, "/folders");
  const tree = folderTree(folders.data, "vm");
  const [chosen, setChosen] = useState<
    Record<"pools" | "networks" | "groups", Record<string, string>>
  >({ pools: {}, networks: {}, groups: {} });
  const maps = {
    pools: defaultMap(
      sources.pools,
      (pools.data ?? []).map((p) => p.name),
      chosen.pools,
    ),
    networks: defaultMap(
      sources.networks,
      (networks.data ?? []).map((n) => n.name),
      chosen.networks,
    ),
    groups: defaultMap(
      sources.groups,
      (groups.data ?? []).map((g) => g.name),
      chosen.groups,
    ),
  };
  const listsLoaded =
    target !== undefined && pools.isSuccess && networks.isSuccess && groups.isSuccess;
  const mapsFilled = Object.values(maps).every((m) => Object.values(m).every((d) => d !== ""));
  // 대역폭은 적는 동안 묻지 않는다(미리 보기마다 대상 클러스터를 부른다)
  const typed = useDebounced(bandwidth, 400);
  const mib = Number(typed);
  const bandwidthOk = typed === "" || (Number.isInteger(mib) && mib >= 0);
  const body: FleetMigrateRequest = {
    remote: name,
    ...(node && { node }),
    ...(folder && { folder }),
    ...(mapBody(maps.pools) && { pools: mapBody(maps.pools) }),
    ...(mapBody(maps.networks) && { networks: mapBody(maps.networks) }),
    ...(mapBody(maps.groups) && { security_groups: mapBody(maps.groups) }),
    ...(typed !== "" && mib > 0 && { bandwidth_mib: mib }),
    ...(!live && start && { start: true }),
    ...(!live && newIps && { new_ips: true }),
  };
  // 꺼서 옮기는데 켜져 있으면 먼저 ACPI로 끈다(없으면 서버가 409 `vm_running`)
  const shutdown = !live && vm.spec.power === "running";
  const ready = listsLoaded && mapsFilled && bandwidthOk;
  const send = (dryRun: boolean) =>
    live
      ? call(
          api.POST("/vms/{key}/fleet-migrate", {
            params: { path: { key: vm.id }, query: dryRun ? { dry_run: true } : {} },
            body,
          }),
        )
      : call(
          api.POST("/vms/{key}/fleet-move", {
            params: {
              path: { key: vm.id },
              query: { ...(dryRun && { dry_run: true }), ...(shutdown && { shutdown: true }) },
            },
            body,
          }),
        );
  const preview = useQuery({
    queryKey: ["fleet-move-preview", vm.id, live, shutdown, body],
    queryFn: () => send(true) as Promise<FleetMigratePreview>,
    enabled: ready && typed === bandwidth,
    retry: false,
    refetchOnWindowFocus: false,
    placeholderData: keepPreviousData,
  });
  const shown = ready && !preview.isPlaceholderData ? preview : undefined;

  async function submit() {
    const task = (await send(false)) as unknown as Task;
    trackTask(task, t("fleet.move.op", { vm: vm.name, cluster: target?.name ?? name }));
  }

  return (
    <CreateSheet
      title={t("migrate.title", { name: vm.name })}
      description={t("fleet.move.description")}
      submitLabel={live ? t("fleet.move.submitLive") : t("fleet.move.submitCold")}
      submitDisabled={!shown?.data || preview.isFetching || !can("vm.fleet_move")}
      size="xl"
      returnFocus={returnFocus}
      onClose={onClose}
      onSubmit={submit}
    >
      {where}
      <Field
        id="fleet-move-remote"
        label={t("fleet.move.remote")}
        help={t("fleet.move.remoteHint")}
      >
        {(a11y) => (
          <NativeSelect
            id="fleet-move-remote"
            className="w-full"
            value={target ? remote : ""}
            onChange={(e) => {
              setRemote(e.target.value);
              setNode("");
              setFolder("");
              setChosen({ pools: {}, networks: {}, groups: {} });
            }}
            {...a11y}
          >
            <NativeSelectOption value="" disabled>
              {t("fleet.move.pickRemote")}
            </NativeSelectOption>
            {targets.map((x) => (
              <NativeSelectOption key={x.remote} value={x.remote} disabled={x.blocked !== null}>
                {x.blocked ? t(`fleet.move.blocked.${x.blocked}`, { name: x.name }) : x.name}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        )}
      </Field>
      {fleet.isSuccess && targets.length === 0 && (
        <p className="text-sm text-muted-foreground">{t("fleet.move.noRemotes")}</p>
      )}
      {fleet.isError && (
        <p role="alert" className="text-sm text-destructive">
          {fleet.error instanceof ApiError && fleet.error.status === 403
            ? t("fleet.move.adminOnly")
            : errorMessage(t, fleet.error)}
        </p>
      )}
      <fieldset className="flex flex-col gap-2">
        <legend className="mb-1 text-sm font-medium">{t("fleet.move.mode")}</legend>
        <div className="grid gap-2 sm:grid-cols-2">
          {(["live", "cold"] as const).map((m) => (
            <label
              key={m}
              className="flex items-start gap-3 rounded-lg border bg-card p-3 text-sm has-[:checked]:border-brand"
            >
              <input
                type="radio"
                name="fleet-move-mode"
                className="mt-1"
                checked={(m === "live") === live}
                disabled={m === "live" && (!running || confidential)}
                onChange={() => setMode(m)}
              />
              <span className="flex min-w-0 flex-col">
                <span className="font-medium">{t(`fleet.move.modes.${m}`)}</span>
                <span className="text-xs text-muted-foreground">
                  {m === "live" && confidential
                    ? t("fleet.move.liveConfidential")
                    : m === "live" && !running
                      ? t("fleet.move.liveNeedsRunning")
                      : t(`fleet.move.modes.${m}Hint`)}
                </span>
              </span>
            </label>
          ))}
        </div>
        {shutdown && <p className="text-sm text-warning-fg">{t("fleet.move.shutdownFirst")}</p>}
      </fieldset>
      {target && (
        <>
          <div className="grid gap-4 sm:grid-cols-2">
            <Field id="fleet-move-node" label={t("fleet.move.node")}>
              {(a11y) => (
                <NativeSelect
                  id="fleet-move-node"
                  className="w-full"
                  value={node}
                  onChange={(e) => setNode(e.target.value)}
                  {...a11y}
                >
                  <NativeSelectOption value="">{t("fleet.move.auto")}</NativeSelectOption>
                  {target.nodes
                    .filter((n) => n.role !== "witness")
                    .map((n) => (
                      <NativeSelectOption
                        key={n.id}
                        value={n.name}
                        disabled={!n.online || n.maintenance}
                      >
                        {n.name}
                      </NativeSelectOption>
                    ))}
                </NativeSelect>
              )}
            </Field>
            <Field id="fleet-move-folder" label={t("fleet.move.folder")}>
              {(a11y) => (
                <NativeSelect
                  id="fleet-move-folder"
                  className="w-full"
                  value={folder}
                  onChange={(e) => setFolder(e.target.value)}
                  {...a11y}
                >
                  <NativeSelectOption value="">{t("folders.root")}</NativeSelectOption>
                  {tree.folders.map((f) => (
                    <NativeSelectOption key={f.id} value={f.id}>
                      {folderPath(tree, f.id)}
                    </NativeSelectOption>
                  ))}
                </NativeSelect>
              )}
            </Field>
          </div>
          {!listsLoaded ? (
            <p role="status" className="text-sm text-muted-foreground">
              {pools.error || networks.error || groups.error
                ? errorMessage(t, pools.error ?? networks.error ?? groups.error)
                : t("fleet.move.loading", { name: target.name })}
            </p>
          ) : (
            <>
              <MapTable
                id="pool"
                title={t("fleet.move.poolMap")}
                map={maps.pools}
                options={(pools.data ?? []).map((p) => p.name)}
                chip={(source) => poolChip(t, vm, volumes.data ?? [], source, shown?.data)}
                onChange={(s, d) => setChosen((c) => ({ ...c, pools: { ...c.pools, [s]: d } }))}
              />
              <MapTable
                id="network"
                title={t("fleet.move.networkMap")}
                map={maps.networks}
                options={(networks.data ?? []).map((n) => n.name)}
                chip={(source) => networkChip(t, vm, source, shown?.data)}
                onChange={(s, d) =>
                  setChosen((c) => ({ ...c, networks: { ...c.networks, [s]: d } }))
                }
              />
              <MapTable
                id="group"
                title={t("fleet.move.groupMap")}
                map={maps.groups}
                options={(groups.data ?? []).map((g) => g.name)}
                onChange={(s, d) => setChosen((c) => ({ ...c, groups: { ...c.groups, [s]: d } }))}
              />
              {!mapsFilled && (
                <p role="alert" className="text-sm text-destructive">
                  {t("fleet.move.mapMissing", { name: target.name })}
                </p>
              )}
            </>
          )}
          <div className="grid gap-4 sm:grid-cols-2">
            <Field
              id="fleet-move-bandwidth"
              label={t("fleet.move.bandwidth")}
              help={t("fleet.move.bandwidthHint")}
              error={bandwidthOk ? undefined : "fleet.move.bandwidthError"}
            >
              {(a11y) => (
                <Input
                  id="fleet-move-bandwidth"
                  inputMode="numeric"
                  value={bandwidth}
                  placeholder={t("fleet.move.bandwidthDefault")}
                  onChange={(e) => setBandwidth(e.target.value.trim())}
                  {...a11y}
                />
              )}
            </Field>
            {!live && (
              <div className="flex flex-col gap-2 pt-1">
                <div className="flex items-center gap-2">
                  <Checkbox
                    id="fleet-move-start"
                    checked={start}
                    onCheckedChange={(on) => setStart(on === true)}
                  />
                  <Label htmlFor="fleet-move-start">{t("fleet.move.start")}</Label>
                </div>
                <div className="flex items-center gap-2">
                  <Checkbox
                    id="fleet-move-new-ips"
                    checked={newIps}
                    onCheckedChange={(on) => setNewIps(on === true)}
                  />
                  <Label htmlFor="fleet-move-new-ips">{t("fleet.move.newIps")}</Label>
                </div>
              </div>
            )}
          </div>
          {ready && (
            <Preview
              preview={shown?.data}
              error={shown?.error ?? null}
              pending={!shown || preview.isFetching}
              live={live}
              onCold={() => setMode("cold")}
            />
          )}
        </>
      )}
    </CreateSheet>
  );
}

type T = ReturnType<typeof useTranslation>["t"];

/** 이 풀의 디스크가 같은 저장소(복사 없음)인지·복사할 양 */
function poolChip(
  t: T,
  vm: Vm,
  volumes: readonly { id: string; name: string; spec: { pool: string } }[],
  source: string,
  preview: FleetMigratePreview | undefined,
) {
  if (!preview) return null;
  const ids = new Set(
    (vm.spec.disks ?? []).flatMap((d) => {
      const v = volumes.find((x) => x.name === d.volume);
      return v && v.spec.pool === source ? [v.id] : [];
    }),
  );
  const disks = (preview.disks ?? []).filter((d) => ids.has(d.volume));
  if (disks.length === 0) return null;
  if (disks.every((d) => d.mode === "shared")) {
    return <StatusChip tone="success">{t("fleet.move.shared")}</StatusChip>;
  }
  const bytes = disks.reduce((sum, d) => sum + d.bytes, 0);
  return (
    <StatusChip tone="neutral">{t("fleet.move.copy", { size: formatBytes(bytes) })}</StatusChip>
  );
}

/** 이 네트워크의 NIC가 대상에서 같은 L2인지(가장 나쁜 것) */
function networkChip(t: T, vm: Vm, source: string, preview: FleetMigratePreview | undefined) {
  if (!preview) return null;
  const indexes = new Set(
    (vm.spec.nics ?? []).flatMap((n, i) => (n.network === source ? [i] : [])),
  );
  const nics = (preview.nics ?? []).filter((n) => indexes.has(n.index));
  if (nics.length === 0) return null;
  const l2 = nics.some((n) => n.l2 === "different")
    ? "different"
    : nics.some((n) => n.l2 === "unknown")
      ? "unknown"
      : "same";
  return (
    <StatusChip
      tone={L2_TONE[l2]}
      hint={
        l2 === "unknown"
          ? stateHint("fleet.l2Unknown")
          : l2 === "different" && stateHint("fleet.l2Different")
      }
    >
      {t(`fleet.move.l2.${l2}`)}
    </StatusChip>
  );
}

/** 맵 한 묶음: 원본 이름 → 대상 고르기 (+ 칩) */
function MapTable({
  id,
  title,
  map,
  options,
  chip,
  onChange,
}: {
  id: string;
  title: string;
  map: Record<string, string>;
  options: readonly string[];
  chip?: (source: string) => ReactNode;
  onChange(source: string, target: string): void;
}) {
  const { t } = useTranslation();
  const rows = Object.entries(map);
  if (rows.length === 0) return null;
  return (
    <fieldset className="flex min-w-0 flex-col gap-2">
      <legend className="mb-1 text-sm font-medium">{title}</legend>
      <ul className="flex flex-col gap-2">
        {rows.map(([source, dest], i) => (
          <li
            key={source}
            className="grid min-w-0 grid-cols-1 items-center gap-x-3 gap-y-1 sm:grid-cols-[minmax(0,2fr)_minmax(0,3fr)_11rem]"
          >
            <span className="truncate font-mono text-[13px]" title={source}>
              {source}{" "}
              <span aria-hidden className="text-muted-foreground">
                →
              </span>
            </span>
            <NativeSelect
              id={`fleet-map-${id}-${i}`}
              aria-label={t("fleet.move.mapTo", { name: source })}
              className="w-full"
              value={dest}
              onChange={(e) => onChange(source, e.target.value)}
            >
              <NativeSelectOption value="" disabled>
                {t("fleet.move.pick")}
              </NativeSelectOption>
              {options.map((o) => (
                <NativeSelectOption key={o} value={o}>
                  {o === source ? t("fleet.move.sameName", { name: o }) : o}
                </NativeSelectOption>
              ))}
            </NativeSelect>
            <span className="min-h-5 min-w-0">{chip?.(source)}</span>
          </li>
        ))}
      </ul>
    </fieldset>
  );
}

/** 서버 미리 보기(`dry_run`): 막힘(409)·경고·대상 노드 */
function Preview({
  preview,
  error,
  pending,
  live,
  onCold,
}: {
  preview: FleetMigratePreview | undefined;
  error: unknown;
  pending: boolean;
  live: boolean;
  onCold(): void;
}) {
  const { t, i18n } = useTranslation();
  if (error) {
    const code = blockCode(error);
    const known = code !== null && i18n.exists(`fleet.move.codes.${code}`);
    return (
      <div
        role="alert"
        className="flex flex-col gap-2 rounded-md border border-danger bg-danger-soft text-danger-fg px-3 py-2 text-sm"
      >
        <p className="font-medium">{t("fleet.move.blockedTitle")}</p>
        <p className="break-words">
          {known ? t(`fleet.move.codes.${code}`) : errorMessage(t, error)}
        </p>
        {live && suggestCold(error) && (
          <div className="flex flex-wrap items-center gap-2">
            <p className="text-muted-foreground">{t("fleet.move.coldHint")}</p>
            <Button type="button" size="sm" variant="outline" onClick={onCold}>
              {t("fleet.move.useCold")}
            </Button>
          </div>
        )}
      </div>
    );
  }
  if (!preview || pending) {
    return (
      <p role="status" className="text-sm text-muted-foreground">
        {t("fleet.move.checking")}
      </p>
    );
  }
  const warnings = [...(preview.blocked ?? []), ...(preview.warnings ?? [])];
  const copy = (preview.disks ?? []).reduce((sum, d) => sum + (d.mode === "copy" ? d.bytes : 0), 0);
  return (
    <div
      role="status"
      className="flex flex-col gap-1.5 rounded-md border bg-muted/30 px-3 py-2 text-sm"
    >
      <p className="font-medium">{t("fleet.move.ready")}</p>
      <p className="text-muted-foreground">
        {t("fleet.move.summary", {
          node: preview.target_node_name ?? preview.target_node ?? "—",
          size: formatBytes(copy),
        })}
      </p>
      {(preview.nics ?? []).some((n) => !n.ip_kept) && (
        <p className="text-muted-foreground">{t("fleet.move.ipsChange")}</p>
      )}
      {warnings.length > 0 && (
        <>
          <p className="font-medium text-warning-fg">{t("fleet.move.warnings")}</p>
          <ul className="list-disc pl-5">
            {warnings.map((w) => (
              <li key={w} className="break-words">
                {w}
              </li>
            ))}
          </ul>
        </>
      )}
    </div>
  );
}
