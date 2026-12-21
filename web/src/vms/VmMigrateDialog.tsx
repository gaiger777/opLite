import { useQuery } from "@tanstack/react-query";
import { lazy, type ReactNode, type RefObject, Suspense, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";

import { call, useApi } from "@/api/client";
import { useList } from "@/api/live";
import { useTaskIndex } from "@/api/taskIndex";
import type { Node, Vm } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { Field } from "@/components/Field";
import { FormDialog } from "@/components/FormDialog";
import { ListPending } from "@/components/ListPending";
import { Checkbox } from "@/components/ui/checkbox";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { useVmCan } from "@/auth/usePermissions";
import { useVmCpu } from "@/cpu/cpu";
import { loadFleetStrings } from "@/fleet/strings";
import { errorMessage } from "@/i18n/errors";
import { formatBytes } from "@/lib/format";
import { numaInUse, useVmNuma } from "@/numa/numa";
import { poolsUsableOn } from "@/storage/pools";
import { clusterHas } from "@/storage/san";
import { trackTask } from "@/tasks/tasks";
import { availability, isStopped, moveAvailability } from "@/vms/actions";
import { fleetReady, localDisks, migrationTargets } from "@/vms/migrate";

// 다른 클러스터로 옮기기(계획 90-9): 고를 때 부품과 문구(`fleet/i18n`)를 함께 받는다. 칸이 많아 옆 서랍이다.
const FleetMoveSheet = lazy(() =>
  Promise.all([
    import("@/fleet/FleetMoveForm"),
    import("@/fleet/strings").then((m) => m.loadFleetStrings()),
  ]).then(([m]) => ({ default: m.FleetMoveSheet })),
);

type Where = "here" | "remote";

/**
 * VM 옮기기 대화상자. 열 때만 그린다. 다른 클러스터로 옮길 수 있으면(이 VM의 `vm.fleet_move` + 이 클러스터의 모든 노드가
 * `fleet-migrate`) 위에 "이 클러스터 / 다른 클러스터"를 고른다(설계 §7.6) — 어느 쪽이든 라이브·콜드 마이그레이션이다.
 */
export function VmMigrateDialog({
  vm,
  initialNode,
  initialWhere,
  initialRemote,
  initialMode,
  onClose,
  returnFocus,
}: {
  vm: Vm;
  /** 미리 고를 노드 id(팔레트의 `migrate web to node2`). 후보가 아니면 첫 후보다. */
  initialNode?: string;
  /** 처음 고른 쪽(없으면 이 클러스터에서 옮길 수 없고 다른 클러스터로 옮길 수 있을 때만 다른 클러스터) */
  initialWhere?: Where;
  /** 다른 클러스터 쪽에 미리 고를 원격·방식(이전 마법사) */
  initialRemote?: string;
  initialMode?: "live" | "cold";
  onClose(): void;
  returnFocus?: RefObject<HTMLElement | null>;
}) {
  const { t, i18n } = useTranslation();
  const can = useVmCan(vm);
  const nodes = useList("node");
  const vmTasks = useTaskIndex().get(vm.id) ?? [];
  const fleet = can("vm.fleet_move") && fleetReady(nodes.data);
  // 이 클러스터 안으로 옮기기는 `vm.migrate`(노드를 고르려면 노드 읽기도 — 대화상자가 그렇다고 말한다)
  const local = can("vm.migrate");
  const localOk = local && moveAvailability(vm, vmTasks).ok;
  const [chosen, setWhere] = useState<Where | null>(initialWhere ?? null);
  const where = chosen ?? (!localOk && fleet ? "remote" : "here");
  // 고르기 문구는 `fleet/i18n`에 있다(첫 화면 문구 묶음 밖) — 옮길 수 있을 때만 받는다.
  const [strings, setStrings] = useState(() => i18n.exists("fleet.move.where.here"));
  useEffect(() => {
    if (fleet && !strings) void loadFleetStrings().then(() => setStrings(true));
  }, [fleet, strings]);
  const choice = fleet && local && strings && (
    <fieldset className="flex flex-col gap-1.5">
      <legend className="mb-1 text-sm font-medium">{t("fleet.move.where.label")}</legend>
      <div className="flex flex-wrap gap-2">
        {(["here", "remote"] as const).map((w) => (
          <label
            key={w}
            className="flex items-center gap-2 rounded-md border px-3 py-1.5 text-sm has-[:checked]:border-brand"
          >
            <input
              type="radio"
              name="migrate-where"
              checked={where === w}
              onChange={() => setWhere(w)}
            />
            {t(`fleet.move.where.${w}`)}
          </label>
        ))}
      </div>
    </fieldset>
  );
  if (where === "remote" && fleet) {
    return (
      <Suspense fallback={null}>
        <FleetMoveSheet
          vm={vm}
          where={choice}
          initialRemote={initialRemote}
          initialMode={initialMode}
          onClose={onClose}
          returnFocus={returnFocus}
        />
      </Suspense>
    );
  }
  return (
    <LocalMigrateDialog
      vm={vm}
      initialNode={initialNode}
      where={choice || undefined}
      onClose={onClose}
      returnFocus={returnFocus}
    />
  );
}

type Mode = "live" | "cold";

/** 노드 칸의 "자동 — 자원이 남는 노드"(라이브만 — 서버가 비우기와 같은 규칙으로 고른다) */
const AUTO = "auto";

/**
 * VM을 이 클러스터의 다른 노드로: 라이브 마이그레이션(실행 중인 VM, `POST /vms/{key}/migrate`)이나 콜드 마이그레이션(`POST
 * /vms/{key}/move` — 꺼진 VM은 노드만 바꾸고, 켜진 VM은 끄고 옮겨 다시 켠다. 공유 풀 디스크만 옮긴다)
 */
function LocalMigrateDialog({
  vm,
  initialNode,
  where,
  onClose,
  returnFocus,
}: {
  vm: Vm;
  initialNode?: string;
  where?: ReactNode;
  onClose(): void;
  returnFocus?: RefObject<HTMLElement | null>;
}) {
  const api = useApi();
  const { t } = useTranslation();
  const perms = usePermissions();
  // 배치 규칙을 넘는 것은 규칙을 쓸 수 있는 사용자(admin)만이다(서버도 403으로 막는다).
  const mayForce = perms.can("write", "placement-rule");
  const [force, setForce] = useState(false);
  const nodes = useList("node");
  const volumes = useList("volume");
  const pools = useList("storage-pool");
  const snapshots = useList("snapshot");
  const vmTasks = useTaskIndex().get(vm.id) ?? [];
  const targets = migrationTargets(vm, nodes.data ?? []);
  // 노드를 미리 고르지 않았으면 자동이다.
  const [chosen, setChosen] = useState<string>(initialNode ?? AUTO);
  // 팔레트가 고른 노드가 그 사이 후보에서 빠졌으면 다른 노드로 바꾸지 않고, 사용자가 다시 고를 때까지 보내지 않는다.
  const dropped =
    chosen !== AUTO && nodes.data !== undefined && !targets.some((n) => n.id === chosen)
      ? (nodes.data.find((n) => n.id === chosen)?.name ?? chosen)
      : undefined;
  // VM의 CPU를 받을 수 있는지(계획 63 `GET /vms/{key}/cpu`): 못 받는 노드는 고를 수 없고 까닭을 보인다. 읽지 못하면
  // 서버가 409로 알린다.
  const cpu = useVmCpu(vm.id);
  const fitOf = (n: Node) => cpu.data?.nodes.find((f) => f.node === n.name);
  // 전용 CPU·hugepages·vNUMA를 받을 수 있는지(계획 64 `GET /vms/{key}/numa`): 그 칸을 쓰는 VM만 묻는다. 못 받는 노드는
  // CPU처럼 고를 수 없고 까닭을 보인다.
  const usesNuma = numaInUse(vm.spec) || vm.status.hardware?.numa != null;
  const numa = useVmNuma(vm.id, usesNuma);
  const numaFitOf = (n: Node) => numa.data?.nodes.find((f) => f.node === n.name);
  const cpuOk = (n: Node) => fitOf(n)?.can_run !== false && numaFitOf(n)?.fits !== false;
  // 대화상자를 연 사이 VM이 멈추거나 옮기기 시작했을 수 있다.
  const liveAble = availability(vm, "migrate", vmTasks);
  const coldAble = availability(vm, "move", vmTasks);
  // 처음에는 라이브(되면), 아니면 콜드
  const [mode, setMode] = useState<Mode>(liveAble.ok || !coldAble.ok ? "live" : "cold");
  const live = mode === "live";
  const able = live ? liveAble : coldAble;
  // 자동은 라이브만이다(콜드는 첫 후보). 서버가 고를 노드를 미리 본다(아무것도 바꾸지 않는다) — 노드 이름을 볼 수 없는
  // 사용자에게는 이름이 비어 온다.
  const auto = live && chosen === AUTO;
  const preview = useQuery({
    queryKey: ["vm-migrate-preview", vm.id],
    queryFn: () =>
      call(
        api.POST("/vms/{key}/migrate", {
          params: { path: { key: vm.id }, query: { dry_run: true } },
          body: {},
        }),
      ),
    enabled: auto && liveAble.ok,
    retry: false,
  });
  const autoNode = (preview.data as { target?: string } | undefined)?.target ?? "";
  // 자동이 아닌데 고르지 않았으면(콜드) CPU·NUMA를 받을 수 있는 첫 후보
  const target =
    dropped !== undefined || auto
      ? undefined
      : (targets.find((n) => n.id === chosen) ?? targets.find(cpuOk) ?? targets[0]);
  const fit = target && fitOf(target);
  const numaFit = target && numaFitOf(target);
  // 복사할 디스크와 스냅샷을 알 때까지 보내지 않는다.
  const loaded = Boolean(volumes.data && pools.data && snapshots.data);
  const disks = localDisks(vm, volumes.data ?? [], pools.data ?? []);
  const copySize = disks.reduce((sum, d) => sum + d.volume.spec.size_bytes, 0);
  // 스냅샷은 복사하지 않으므로 서버가 거절한다(migration_unsupported).
  const snapshotted =
    live && disks.length > 0 && (snapshots.data ?? []).some((s) => s.spec.vm === vm.id);
  // 고른 노드에서 쓸 수 있는 풀. 비우면(같은 이름의 풀) `pool`을 보내지 않는다.
  const usable = poolsUsableOn(pools.data ?? [], nodes.data ?? [], target?.id);
  // 디스크가 모두 한 풀에 있으면 그 이름의 풀은 기본(같은 이름의 풀)과 같으므로 목록에서 뺀다.
  const sources = new Set(disks.map((d) => d.pool.name));
  const poolChoices = sources.size === 1 ? usable.filter((p) => !sources.has(p.name)) : usable;
  const [chosenPool, setChosenPool] = useState("");
  // 디스크마다 다른 풀(계획 121 — 모든 노드가 `disk-move`를 알 때, 디스크가 둘 이상일 때). 빈 글은 위의 풀
  const perDisk = disks.length > 1 && clusterHas(nodes.data, "disk-move");
  const [diskPools, setDiskPools] = useState<Record<string, string>>({});
  // 고른 노드가 VM의 복제 대상이면 그 복제본 위에 마지막 복제 뒤 바뀐 것만 보낸다. 풀은 복제본의 풀이라 고르지 않는다
  // (다른 풀을 보내면 서버가 409).
  const toReplica =
    target !== undefined && (vm.spec.replication ?? []).some((r) => r.node === target.id);
  const pool = !toReplica && poolChoices.some((p) => p.name === chosenPool) ? chosenPool : "";
  // 같은 이름의 풀을 골랐는데 고른 노드에서 쓸 수 없는 원본 풀(서버가 409로 거절한다)
  const poolOf = (volume: string): string => {
    const chosen = diskPools[volume] ?? "";
    return perDisk && !toReplica && usable.some((p) => p.name === chosen) ? chosen : "";
  };
  const byDisk = Object.fromEntries(
    disks.flatMap((d) => (poolOf(d.volume.name) ? [[d.volume.name, poolOf(d.volume.name)]] : [])),
  );
  const missingPool =
    target && !toReplica && pool === ""
      ? disks.find(
          (d) => poolOf(d.volume.name) === "" && !usable.some((p) => p.name === d.pool.name),
        )?.pool.name
      : undefined;

  async function submit() {
    if (auto) {
      const task = await call(
        api.POST("/vms/{key}/migrate", { params: { path: { key: vm.id } }, body: {} }),
      );
      trackTask(task, t("migrate.opAuto", { vm: vm.name }));
      return;
    }
    if (!target) {
      return false;
    }
    if (!live) {
      const task = await call(
        api.POST("/vms/{key}/move", {
          params: { path: { key: vm.id } },
          body: { node: target.id, cold: true },
        }),
      );
      trackTask(task, t("migrate.opCold", { vm: vm.name, node: target.name }));
      return;
    }
    const task = await call(
      api.POST("/vms/{key}/migrate", {
        params: { path: { key: vm.id } },
        body: {
          node: target.id,
          ...(disks.length > 0 && pool !== "" && { pool }),
          ...(Object.keys(byDisk).length > 0 && { pools: byDisk }),
          ...(force && { force: true }),
        },
      }),
    );
    trackTask(task, t("migrate.op", { vm: vm.name, node: target.name }));
  }

  return (
    <FormDialog
      title={t("migrate.title", { name: vm.name })}
      description={t(live ? "migrate.description" : "migrate.descriptionCold")}
      submitLabel={t(live ? "migrate.submit" : "migrate.submitCold")}
      submitDisabled={
        !able.ok ||
        (auto ? preview.isPending || preview.isError : !target) ||
        !loaded ||
        snapshotted ||
        (!live && disks.length > 0) ||
        (live && missingPool !== undefined) ||
        // CPU 확인을 읽는 동안은 보내지 않는다(읽지 못하면 서버가 정한다 — 리뷰 1 웹 #9).
        cpu.isPending ||
        fit?.can_run === false ||
        (usesNuma && numa.isPending) ||
        numaFit?.fits === false
      }
      returnFocus={returnFocus}
      onClose={onClose}
      onSubmit={submit}
    >
      {where}
      <fieldset className="flex flex-col gap-1.5">
        <legend className="mb-1 text-sm font-medium">{t("migrate.mode")}</legend>
        <div className="grid gap-2 sm:grid-cols-2">
          {(["live", "cold"] as const).map((m) => {
            const mAble = m === "live" ? liveAble : coldAble;
            return (
              <label
                key={m}
                className="flex items-start gap-2 rounded-md border px-3 py-2 text-sm has-[:checked]:border-brand has-[:disabled]:opacity-60"
              >
                <input
                  type="radio"
                  name="migrate-mode"
                  className="mt-1"
                  checked={mode === m}
                  disabled={!mAble.ok && mode !== m}
                  onChange={() => setMode(m)}
                />
                <span className="flex min-w-0 flex-col">
                  <span className="font-medium">{t(`migrate.modes.${m}`)}</span>
                  <span className="text-xs text-muted-foreground">
                    {mAble.ok ? t(`migrate.modes.${m}Hint`) : t(mAble.reason)}
                  </span>
                </span>
              </label>
            );
          })}
        </div>
      </fieldset>
      {!able.ok && <p className="text-sm text-muted-foreground">{t(able.reason)}</p>}
      {!live && able.ok && (
        <p className="text-sm text-muted-foreground">
          {t(isStopped(vm) ? "migrate.coldStopped" : "migrate.coldRunning")}
        </p>
      )}
      {!perms.reads("node") ? (
        // 노드 목록은 루트 `cluster.read`다. 없으면 목록이 오지 않으니 기다리지 않고 그렇다고 말한다.
        <p className="text-sm text-muted-foreground">{t("migrate.needsClusterRead")}</p>
      ) : !nodes.data ? (
        <ListPending error={nodes.error} />
      ) : (
        targets.length === 0 && (
          <p className="text-sm text-muted-foreground">{t("migrate.noTarget")}</p>
        )
      )}
      {dropped && (
        <p className="text-sm text-warning-fg">{t("migrate.nodeDropped", { node: dropped })}</p>
      )}
      <Field
        id="migrate-node"
        label={t("migrate.node")}
        help={t("help.migrate.node")}
        info="migrate.node"
      >
        {(a11y) => (
          <NativeSelect
            id="migrate-node"
            className="w-full"
            value={auto ? AUTO : (target?.id ?? "")}
            onChange={(e) => setChosen(e.target.value)}
            {...a11y}
          >
            {live && (
              <NativeSelectOption value={AUTO}>
                {autoNode ? t("migrate.autoNode", { node: autoNode }) : t("migrate.auto")}
              </NativeSelectOption>
            )}
            {dropped !== undefined && (
              <NativeSelectOption value="" disabled>
                {t("migrate.chooseNode")}
              </NativeSelectOption>
            )}
            {targets.map((n) => (
              <NativeSelectOption key={n.id} value={n.id} disabled={!cpuOk(n)}>
                {fitOf(n)?.can_run === false
                  ? t("migrate.cpuCannot", { node: n.name })
                  : numaFitOf(n)?.fits === false
                    ? t("migrate.numaCannot", { node: n.name })
                    : n.name}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        )}
      </Field>
      {auto && preview.isError && (
        <p role="alert" className="text-sm text-destructive">
          {errorMessage(t, preview.error)}
        </p>
      )}
      {fit?.can_run === false && (
        <p role="alert" className="text-sm text-destructive">
          {fit.reason ?? t("migrate.cpuCannot", { node: fit.node })}
        </p>
      )}
      {fit?.can_run !== false && numaFit?.fits === false && (
        <p role="alert" className="text-sm text-destructive">
          {numaFit.reason ?? t("migrate.numaCannot", { node: numaFit.node })}
        </p>
      )}
      {/* `host`·`max` VM: 대상에 없는 플래그를 게스트가 쓰고 있을 수 있다(막지 않는다, 설계 §10). */}
      {(fit?.warnings ?? []).length > 0 && (
        <div
          role="status"
          className="rounded-md border border-warning/50 bg-warning-soft px-3 py-2 text-sm"
        >
          <p className="font-medium">{t("migrate.cpuWarning")}</p>
          <ul className="list-disc pl-5">
            {(fit?.warnings ?? []).map((w) => (
              <li key={w}>{w}</li>
            ))}
          </ul>
        </div>
      )}
      {!live && disks.length > 0 && (
        <p role="alert" className="text-sm text-destructive">
          {t("migrate.coldLocalDisks", { disks: disks.map((d) => d.volume.name).join(", ") })}
        </p>
      )}
      {live && disks.length > 0 && (
        <>
          <div className="flex flex-col gap-1 text-sm">
            <p className="font-medium">{t("migrate.localDisks")}</p>
            <ul className="list-disc pl-5">
              {disks.map(({ volume, pool: from }) => (
                <li key={volume.id}>
                  {t("migrate.localDisk", {
                    volume: volume.name,
                    pool: from.name,
                    size: formatBytes(volume.spec.size_bytes),
                  })}
                </li>
              ))}
            </ul>
          </div>
          {!toReplica && !auto && (
            <Field
              id="migrate-pool"
              label={t("migrate.pool")}
              help={t("help.migrate.pool")}
              info="migrate.pool"
            >
              {(a11y) => (
                <NativeSelect
                  id="migrate-pool"
                  className="w-full"
                  value={pool}
                  onChange={(e) => setChosenPool(e.target.value)}
                  {...a11y}
                >
                  <NativeSelectOption value="">{t("migrate.samePool")}</NativeSelectOption>
                  {poolChoices.map((p) => (
                    <NativeSelectOption key={p.id} value={p.name}>
                      {p.name}
                    </NativeSelectOption>
                  ))}
                </NativeSelect>
              )}
            </Field>
          )}
          {perDisk &&
            !auto &&
            !toReplica &&
            disks.map(({ volume }) => (
              <Field
                key={volume.id}
                id={`migrate-pool-${volume.id}`}
                label={t("migrate.diskPool", { volume: volume.name })}
              >
                {(a11y) => (
                  <NativeSelect
                    id={`migrate-pool-${volume.id}`}
                    className="w-full"
                    value={poolOf(volume.name)}
                    onChange={(e) => setDiskPools((m) => ({ ...m, [volume.name]: e.target.value }))}
                    {...a11y}
                  >
                    <NativeSelectOption value="">{t("migrate.diskPoolDefault")}</NativeSelectOption>
                    {usable.map((p) => (
                      <NativeSelectOption key={p.id} value={p.name}>
                        {p.name}
                      </NativeSelectOption>
                    ))}
                  </NativeSelect>
                )}
              </Field>
            ))}
          {missingPool !== undefined && target && (
            <p
              role="alert"
              className="rounded-md border border-warning/50 bg-warning-soft px-3 py-2 text-sm"
            >
              {t("migrate.noSamePool", { node: target.name, pool: missingPool })}
            </p>
          )}
          <p className="text-sm text-muted-foreground">
            {snapshotted
              ? t("migrate.snapshots")
              : toReplica
                ? t("migrate.replicaNote")
                : t("migrate.copyNote", { count: disks.length, size: formatBytes(copySize) })}
          </p>
        </>
      )}
      {/* 자동으로 고른 노드는 배치 규칙을 넘지 않는다(서버도 400). */}
      {live && mayForce && !auto && (
        <div className="flex flex-col gap-1.5">
          <div className="flex items-center gap-2">
            <Checkbox
              id="migrate-force"
              checked={force}
              onCheckedChange={(on) => setForce(on === true)}
            />
            <Label htmlFor="migrate-force">{t("migrate.force")}</Label>
          </div>
          <p className="text-xs text-muted-foreground">{t("migrate.forceHint")}</p>
        </div>
      )}
    </FormDialog>
  );
}
