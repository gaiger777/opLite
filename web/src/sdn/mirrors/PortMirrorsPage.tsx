// 네트워크 › 포트 미러링(계획 183): VM NIC의 패킷을 센서 VM이나 외부 수집기로 복사한다. 쓰기는 클러스터 관리자만(서버와 같다).
import { useQueryClient } from "@tanstack/react-query";
import { CopyPlus, Plus } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import { usePermissions } from "@/auth/usePermissions";
import { ConfigRowActions } from "@/components/ConfigRowActions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { CreateSheet } from "@/components/CreateSheet";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { EmptyState } from "@/components/EmptyState";
import { Field } from "@/components/Field";
import { PageHeader } from "@/components/PageHeader";
import { useOpener } from "@/components/RowActions";
import { Stamp } from "@/components/Stamp";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { useClusterFeature } from "@/flows/feature";
import { ScopePicker } from "@/flows/scope";
import { useScopeText } from "@/flows/SuggestionsPage";
import { validName } from "@/lib/validName";
import {
  DIRECTIONS,
  mirrorErrors,
  mirrorNics,
  type MirrorProblem,
  MIRRORS_KEY,
  mirrorSpec,
  mirrorState,
  type MirrorValues,
  type PortMirror,
  PROTOCOLS,
  useMirrors,
} from "@/sdn/mirrors/api";
import { PORT_MIRROR_FEATURE } from "@/sdn/mirrors/vm";
import { stateHint } from "@/stateHints/stateHint";

const TONE = { active: "success", idle: "neutral", failed: "danger", expired: "neutral" } as const;

const HINT = {
  active: null,
  idle: "net.mirrorIdle",
  failed: "net.mirrorFailed",
  expired: "net.mirrorExpired",
} as const;

/** 복사하지 않는 까닭 */
function mirrorHint(state: keyof typeof HINT) {
  const key = HINT[state];
  return key && stateHint(key);
}

/** 원본·대상의 보일 글 */
function useMirrorText() {
  const { t } = useTranslation();
  const scopeText = useScopeText();
  const vms = useList("vm").data ?? [];
  const nicOf = (vm: string, mac: string) =>
    mirrorNics(vms.find((v) => v.id === vm)).find((n) => n.mac === mac)?.index;
  return {
    source: ({ spec }: PortMirror) => {
      const name = scopeText(spec.source);
      const nic = spec.source_mac && nicOf(spec.source.vms?.[0] ?? "", spec.source_mac);
      return typeof nic === "number" ? `${name} · NIC ${nic + 1}` : name;
    },
    destination: ({ spec: { destination: d } }: PortMirror) => {
      if (d.kind === "collector") {
        return `${d.address} · ${t(`mirrors.protocols.${d.protocol}`)} · ID ${d.id}`;
      }
      const name = vms.find((v) => v.id === d.vm)?.name ?? t("mirrors.deletedVm");
      const nic = nicOf(d.vm, d.mac);
      return nic === undefined ? name : `${name} · NIC ${nic + 1}`;
    },
  };
}

export function PortMirrorsPage() {
  const { t } = useTranslation();
  const admin = usePermissions().has("cluster.admin");
  const old = useClusterFeature(PORT_MIRROR_FEATURE) === "no";
  const queryClient = useQueryClient();
  const mirrors = useMirrors(!old);
  const nodes = useList("node").data ?? [];
  const vms = useList("vm").data ?? [];
  const text = useMirrorText();
  const state = useTableState("port-mirrors");
  const opener = useOpener();
  const [creating, setCreating] = useState(false);
  const [editing, setEditing] = useState<PortMirror | null>(null);
  const [deleting, setDeleting] = useState<PortMirror | null>(null);
  const problem = (p: MirrorProblem) =>
    p.kind === "failed" ? p.message : t(`mirrors.problem.${p.kind}`);
  const lines = (m: PortMirror) => {
    const failed = m.nodes.flatMap((n) =>
      n.error
        ? [
            t("mirrors.problemOn", {
              node: nodes.find((x) => x.id === n.node)?.name ?? n.node,
              problem: problem(n.error),
            }),
          ]
        : [],
    );
    return failed.length === 0 && mirrorState(m) === "idle" ? [t("mirrors.idleHint")] : failed;
  };

  const columns: Column<PortMirror>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (m) => m.name,
      className: "font-medium",
      cell: (m) => m.name,
    },
    {
      id: "state",
      header: t("common.state"),
      value: mirrorState,
      cell: (m) => (
        <div className="flex max-w-72 flex-col items-start gap-1 whitespace-normal">
          <StatusChip tone={TONE[mirrorState(m)]} hint={mirrorHint(mirrorState(m))}>
            {t(`mirrors.state.${mirrorState(m)}`)}
          </StatusChip>
          {!m.expired &&
            lines(m).map((line) => (
              <span key={line} className="text-xs text-muted-foreground">
                {line}
              </span>
            ))}
        </div>
      ),
    },
    { id: "source", header: t("mirrors.source"), value: text.source, cell: text.source },
    {
      id: "destination",
      header: t("mirrors.destination"),
      value: text.destination,
      cell: text.destination,
    },
    {
      id: "direction",
      header: t("mirrors.direction"),
      priority: 2,
      cell: (m) => t(`mirrors.directions.${m.spec.direction ?? "both"}`),
    },
    {
      id: "nics",
      header: t("mirrors.nics"),
      priority: 2,
      value: (m) => m.nics,
      cell: (m) => (
        <div className="flex flex-col gap-1">
          <span className="tabular-nums">{m.nics}</span>
          {m.skipped.length > 0 && (
            <span
              className="text-xs text-muted-foreground"
              title={m.skipped
                .map((s) => {
                  const vm = vms.find((v) => v.id === s.vm)?.name ?? t("mirrors.deletedVm");
                  return `${vm} NIC ${s.nic + 1}: ${t(`mirrors.skip.${s.reason}`)}`;
                })
                .join("\n")}
            >
              {t("mirrors.skipped", { count: m.skipped.length })}
            </span>
          )}
        </div>
      ),
    },
    {
      id: "limit",
      header: t("mirrors.limit"),
      priority: 3,
      value: (m) => m.spec.limit_mbps,
      cell: (m) => t("mirrors.limitValue", { mbps: m.spec.limit_mbps }),
    },
    {
      id: "until",
      header: t("mirrors.until"),
      priority: 3,
      value: (m) => m.spec.until ?? Infinity,
      cell: (m) =>
        m.spec.until ? <Stamp time={new Date(m.spec.until * 1000)} /> : t("mirrors.noEnd"),
    },
    {
      id: "menu",
      header: t("vms.actions"),
      actions: true,
      cell: (m) => (
        <ConfigRowActions
          target={{ kind: "port-mirror", id: m.id, name: m.name }}
          primary={
            admin && {
              id: "edit",
              label: t("table.edit"),
              onSelect: (el) => opener.from(el, () => setEditing(m)),
            }
          }
          items={[
            admin && {
              id: "delete",
              label: t("common.delete"),
              destructive: true,
              onSelect: (el) => opener.from(el, () => setDeleting(m)),
            },
          ]}
        />
      ),
    },
  ];

  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="port-mirrors-title"
        nav="/port-mirrors"
        help="mirrors"
        intro={t("mirrors.intro")}
        actions={
          admin &&
          !old && (
            <Button onClick={() => setCreating(true)}>
              <Plus />
              {t("mirrors.create")}
            </Button>
          )
        }
      />
      {old ? (
        <EmptyState icon={CopyPlus} title={t("mirrors.old")} description={t("mirrors.oldHint")} />
      ) : (
        <DataTable
          id="port-mirrors"
          labelledBy="port-mirrors-title"
          rows={mirrors.data ?? []}
          columns={columns}
          rowId={(m) => m.id}
          rowName={(m) => m.name}
          query={mirrors}
          state={state}
          search={(m) => `${m.name} ${text.source(m)} ${text.destination(m)}`}
          pageSize="fit"
          empty={t("mirrors.empty")}
          emptyState={
            <EmptyState
              diagram="portMirror"
              help="mirrors.page"
              title={t("mirrors.empty")}
              description={t("mirrors.emptyHint")}
            />
          }
        />
      )}
      {creating && <MirrorSheet onClose={() => setCreating(false)} />}
      {editing && (
        <MirrorSheet
          mirror={editing}
          onClose={() => {
            setEditing(null);
            opener.back();
          }}
        />
      )}
      <ConfirmDialog
        open={deleting !== null}
        onOpenChange={(open) => !open && setDeleting(null)}
        returnFocus={opener.ref}
        title={t("mirrors.deleteTitle", { name: deleting?.name })}
        description={t("mirrors.deleteHint")}
        confirmLabel={t("common.delete")}
        onConfirm={async () => {
          const m = deleting!;
          await call(
            api.DELETE("/port-mirrors/{key}", {
              params: { path: { key: m.id }, header: { "If-Match": m.revision } },
            }),
          );
          await queryClient.invalidateQueries({ queryKey: MIRRORS_KEY });
          toast.success(t("mirrors.deleted", { name: m.name }));
        }}
      />
    </div>
  );
}

/** 추가, 또는 `mirror`의 방향·한도·종료 수정(원본과 대상을 바꾸려면 새로 추가한다) */
function MirrorSheet({ mirror, onClose }: { mirror?: PortMirror; onClose(): void }) {
  const { t, i18n } = useTranslation();
  const queryClient = useQueryClient();
  const vms = (useList("vm").data ?? [])
    .filter((v) => !v.spec.template && !v.spec.appliance && mirrorNics(v).length > 0)
    .sort((a, b) => a.name.localeCompare(b.name));
  const text = useMirrorText();
  const [name, setName] = useState("");
  const [tried, setTried] = useState(false);
  const [v, setV] = useState<MirrorValues>({
    scope: { kind: "vm", id: "" },
    sourceMac: "",
    to: "vm",
    vm: "",
    mac: "",
    address: "",
    protocol: "erspan",
    session: "1",
    direction: mirror?.spec.direction ?? "both",
    limit: String(mirror?.spec.limit_mbps ?? 1000),
    hours: "",
  });
  const set = (patch: Partial<MirrorValues>) => setV((old) => ({ ...old, ...patch }));
  const errors = {
    name: !mirror && !validName(name) ? "forms.name" : undefined,
    ...mirrorErrors(v, mirror !== undefined),
  };
  const error = (key: keyof typeof errors) => (tried ? errors[key] : undefined);
  const until = mirror?.spec.until;

  const select = (
    id: string,
    label: string,
    value: string,
    options: readonly { value: string; label: string }[],
    onChange: (value: string) => void,
    more: { help?: string; error?: string } = {},
  ) => (
    <Field id={id} label={label} {...more}>
      {(a11y) => (
        <NativeSelect
          id={id}
          className="w-full"
          value={value}
          onChange={(e) => onChange(e.target.value)}
          {...a11y}
        >
          {options.map((o) => (
            <NativeSelectOption key={o.value} value={o.value}>
              {o.label}
            </NativeSelectOption>
          ))}
        </NativeSelect>
      )}
    </Field>
  );
  const input = (
    key: "address" | "session" | "limit" | "hours",
    label: string,
    help?: string,
    numeric = true,
  ) => (
    <Field id={`mirror-${key}`} label={label} help={help} error={error(key)}>
      {(a11y) => (
        <Input
          id={`mirror-${key}`}
          autoComplete="off"
          inputMode={numeric ? "numeric" : undefined}
          value={v[key]}
          onChange={(e) => set({ [key]: e.target.value })}
          {...a11y}
        />
      )}
    </Field>
  );
  const nics = (vm: string) =>
    mirrorNics(vms.find((x) => x.id === vm)).map((n) => ({
      value: n.mac,
      label: `NIC ${n.index + 1} · ${n.mac}`,
    }));

  return (
    <CreateSheet
      title={mirror ? t("mirrors.editTitle", { name: mirror.name }) : t("mirrors.create")}
      description={mirror && `${text.source(mirror)} → ${text.destination(mirror)}`}
      submitLabel={mirror ? t("common.save") : t("mirrors.create")}
      onClose={onClose}
      onSubmit={async () => {
        setTried(true);
        if (Object.values(errors).some(Boolean)) {
          return false;
        }
        const spec = mirrorSpec(v, mirror?.spec);
        if (mirror) {
          await call(
            api.PUT("/port-mirrors/{key}", {
              params: { path: { key: mirror.id }, header: { "If-Match": mirror.revision } },
              body: { labels: mirror.labels, spec },
            }),
          );
        } else {
          await call(api.POST("/port-mirrors", { body: { name, spec } }));
        }
        await queryClient.invalidateQueries({ queryKey: MIRRORS_KEY });
        toast.success(
          mirror ? t("mirrors.saved", { name: mirror.name }) : t("mirrors.created", { name }),
        );
      }}
    >
      {!mirror && (
        <>
          <Field id="mirror-name" label={t("common.name")} error={error("name")}>
            {(a11y) => (
              <Input
                id="mirror-name"
                autoComplete="off"
                value={name}
                onChange={(e) => setName(e.target.value)}
                {...a11y}
              />
            )}
          </Field>
          <fieldset className="flex flex-col gap-2">
            <legend className="mb-1 text-sm font-medium">{t("mirrors.source")}</legend>
            <ScopePicker
              id="mirror-source"
              scope={v.scope}
              onChange={(scope) => set({ scope, sourceMac: "" })}
              allowAll={false}
            />
            {error("source") && (
              <p role="alert" className="text-sm text-destructive">
                {t(errors.source!)}
              </p>
            )}
          </fieldset>
          {v.scope.kind === "vm" &&
            v.scope.id !== "" &&
            select(
              "mirror-source-nic",
              t("mirrors.sourceNic"),
              v.sourceMac,
              [{ value: "", label: t("mirrors.allNics") }, ...nics(v.scope.id)],
              (sourceMac) => set({ sourceMac }),
            )}
          {select(
            "mirror-to",
            t("mirrors.toKind"),
            v.to,
            [
              { value: "vm", label: t("mirrors.toVm") },
              { value: "collector", label: t("mirrors.toCollector") },
            ],
            (to) => set({ to: to as MirrorValues["to"] }),
          )}
          {v.to === "vm" ? (
            <>
              {select(
                "mirror-vm",
                t("mirrors.vm"),
                v.vm,
                [
                  { value: "", label: t("mirrors.pickVm") },
                  ...vms.map((x) => ({ value: x.id, label: x.name })),
                ],
                (vm) => set({ vm, mac: nics(vm)[0]?.value ?? "" }),
                { error: error("vm") },
              )}
              {v.vm !== "" &&
                select("mirror-nic", t("mirrors.nic"), v.mac, nics(v.vm), (mac) => set({ mac }))}
            </>
          ) : (
            <>
              {input("address", t("mirrors.address"), t("mirrors.plaintext"), false)}
              {select(
                "mirror-protocol",
                t("mirrors.protocol"),
                v.protocol,
                PROTOCOLS.map((p) => ({ value: p, label: t(`mirrors.protocols.${p}`) })),
                (p) => set({ protocol: p as MirrorValues["protocol"] }),
              )}
              {input("session", t("mirrors.session"), t("mirrors.sessionHint"))}
            </>
          )}
        </>
      )}
      {select(
        "mirror-direction",
        t("mirrors.direction"),
        v.direction,
        DIRECTIONS.map((d) => ({ value: d, label: t(`mirrors.directions.${d}`) })),
        (d) => set({ direction: d as MirrorValues["direction"] }),
        { help: t("mirrors.directionHint") },
      )}
      {input("limit", t("mirrors.limitLabel"), t("mirrors.limitHint"))}
      {input(
        "hours",
        t("mirrors.hours"),
        until
          ? t("mirrors.hoursKeep", {
              time: new Date(until * 1000).toLocaleString(i18n.language),
            })
          : t("mirrors.hoursHint"),
      )}
    </CreateSheet>
  );
}
