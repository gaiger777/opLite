// Ceph 화면의 S3 구획(계획 195): 활성화 전에는 무엇인지와 할 일을, 활성화한 뒤에는 주소·인증서·게이트웨이의 상태를 보인다. 쓰기는
// 클러스터 관리자다. 문구는 버킷 화면과 함께 늦게 받는다(`buckets.s3`).
import { useQueryClient } from "@tanstack/react-query";
import { Pencil, Plus, Power } from "lucide-react";
import { type RefObject, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import { usePermissions } from "@/auth/usePermissions";
import {
  addressList,
  CEPH_S3_FEATURE,
  s3Errors,
  type S3GatewayState,
  type S3Values,
  type S3View,
  useS3,
} from "@/buckets/s3";
import { CEPH_KEY } from "@/ceph/ceph";
import { useCertificates } from "@/certs/api";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { CreateSheet } from "@/components/CreateSheet";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { FactsLine } from "@/components/FactsLine";
import { Field } from "@/components/Field";
import { ListPending } from "@/components/ListPending";
import { RowActions, useOpener } from "@/components/RowActions";
import { Section } from "@/components/Section";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { certKey, certRef } from "@/lb/lb";
import { certChoices, useTlsCertificates } from "@/lb/tls/api";
import { stateHint } from "@/stateHints/stateHint";
import { clusterHas } from "@/storage/san";
import { trackTask } from "@/tasks/tasks";

type Gateway = S3View["gateways"][number];
type Open = "settings" | "gateway" | "disable" | null;

const TONE = {
  ok: "success",
  silent: "danger",
  offline: "neutral",
} as const satisfies Record<S3GatewayState, string>;

export function S3Section({ admin }: { admin: boolean }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const nodes = useList("node");
  // 모든 노드가 이 기능을 알아야 켤 수 있다.
  const known = clusterHas(nodes.data, CEPH_S3_FEATURE);
  const s3 = useS3(known);
  const on = !!s3.data;
  const opener = useOpener();
  const [open, setOpen] = useState<Open>(null);
  const close = () => setOpen(null);
  if (!known) {
    return null;
  }
  const button = (what: Open, icon: React.ReactNode, label: string, primary = false) => (
    <Button
      size="sm"
      variant={primary ? "default" : "outline"}
      onClick={(e) => opener.from(e.currentTarget, () => setOpen(what))}
    >
      {icon}
      {label}
    </Button>
  );
  return (
    <Section
      title={t("buckets.s3.title")}
      description={t("buckets.s3.description")}
      actions={
        admin &&
        (on ? (
          <>
            {button("gateway", <Plus />, t("buckets.s3.addGateway"))}
            {button("settings", <Pencil />, t("table.edit"))}
            {button("disable", <Power />, t("buckets.s3.disable"))}
          </>
        ) : (
          s3.data === null && button("settings", <Power />, t("buckets.s3.enable"), true)
        ))
      }
    >
      {s3.data === undefined ? (
        <ListPending error={s3.error} />
      ) : s3.data === null ? (
        <p className="text-sm text-muted-foreground">
          {t(admin ? "buckets.s3.off" : "buckets.offUser")}
        </p>
      ) : (
        <Status view={s3.data} admin={admin} />
      )}
      {open === "settings" && (
        <S3Sheet view={s3.data ?? null} returnFocus={opener.ref} onClose={close} />
      )}
      {open === "gateway" && (
        <GatewaySheet view={s3.data ?? null} returnFocus={opener.ref} onClose={close} />
      )}
      <ConfirmDialog
        open={open === "disable"}
        onOpenChange={(o) => !o && close()}
        returnFocus={opener.ref}
        title={t("buckets.s3.disableTitle")}
        description={t("buckets.s3.disableHint")}
        confirmLabel={t("buckets.s3.disable")}
        typeToConfirm={s3.data?.settings.host}
        onConfirm={async () => {
          trackTask(await call(api.DELETE("/ceph/s3")), t("tasks.op.ceph-s3-disable"));
          await queryClient.invalidateQueries({ queryKey: CEPH_KEY });
        }}
      />
    </Section>
  );
}

function Status({ view, admin }: { view: S3View; admin: boolean }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const state = useTableState("s3-gateways");
  const opener = useOpener();
  const [removing, setRemoving] = useState<Gateway | null>(null);
  const { settings, addresses, gateways, certificate } = view;
  const port = settings.port === 443 ? "" : `:${settings.port}`;
  const columns: Column<Gateway>[] = [
    {
      id: "name",
      header: t("common.node"),
      value: (g) => g.name,
      className: "font-medium",
      cell: (g) => g.name,
    },
    {
      id: "state",
      header: t("common.state"),
      value: (g) => g.state,
      cell: (g) => (
        <StatusChip
          tone={TONE[g.state]}
          hint={g.state !== "ok" && stateHint(`s3Gateway.${g.state}`)}
        >
          {t(`buckets.s3.state.${g.state}`)}
        </StatusChip>
      ),
    },
    {
      id: "addresses",
      header: t("buckets.s3.answering"),
      value: (g) => addresses.filter((a) => a.node === g.name).length,
      cell: (g) =>
        addresses
          .filter((a) => a.node === g.name)
          .map((a) => a.address)
          .join(", ") || "—",
    },
    {
      id: "menu",
      header: t("vms.actions"),
      actions: true,
      cell: (g) =>
        admin && (
          <RowActions
            name={g.name}
            items={[
              {
                id: "remove",
                label: t("ceph.mds.remove"),
                destructive: true,
                reason: gateways.length <= 1 ? t("buckets.s3.lastGateway") : null,
                onSelect: (el) => opener.from(el, () => setRemoving(g)),
              },
            ]}
          />
        ),
    },
  ];
  const unanswered = addresses.filter((a) => a.node === undefined);
  return (
    <div className="flex flex-col gap-3">
      <FactsLine
        facts={[
          {
            label: t("buckets.endpoint"),
            showLabel: true,
            value: `https://${settings.host}${port}`,
          },
          {
            label: t("buckets.s3.addressList"),
            showLabel: true,
            value: addresses.map((a) => a.address).join(", ") || t("buckets.s3.nodeAddresses"),
          },
          {
            label: t("buckets.s3.certificate"),
            showLabel: true,
            value: certificate.name ?? t("buckets.s3.clusterCa"),
          },
          {
            label: t("buckets.expires"),
            showLabel: true,
            value:
              certificate.not_after !== undefined &&
              new Date(certificate.not_after * 1000).toLocaleDateString(),
          },
        ]}
      />
      {unanswered.length > 0 && (
        <p role="status" className="text-sm text-warning-fg">
          {t("buckets.s3.unanswered", { addresses: unanswered.map((a) => a.address).join(", ") })}
        </p>
      )}
      {gateways.length === 1 && (
        <p role="status" className="text-sm text-warning-fg">
          {t("buckets.s3.oneGateway")}
        </p>
      )}
      <DataTable
        id="s3-gateways"
        pageSize={10}
        label={t("buckets.s3.gateways")}
        rows={gateways}
        columns={columns}
        rowId={(g) => g.node}
        rowName={(g) => g.name}
        state={state}
        empty={t("buckets.s3.noGateways")}
      />
      <p className="text-sm">
        <Link to="/buckets" className="font-medium underline underline-offset-4">
          {t("buckets.s3.openBuckets")}
        </Link>
      </p>
      <ConfirmDialog
        open={removing !== null}
        onOpenChange={(o) => !o && setRemoving(null)}
        returnFocus={opener.ref}
        title={t("buckets.s3.removeTitle", { node: removing?.name })}
        description={t("buckets.s3.removeHint")}
        confirmLabel={t("ceph.mds.remove")}
        impact={gateways.length === 2 ? [t("buckets.s3.oneGateway")] : undefined}
        onConfirm={async () => {
          const node = removing!.name;
          const task = await call(
            api.DELETE("/ceph/rgw/{node}", {
              params: { path: { node }, query: { force: gateways.length <= 2 } },
            }),
          );
          trackTask(task, t("tasks.op.ceph-rgw-remove", { node }));
          await queryClient.invalidateQueries({ queryKey: CEPH_KEY });
        }}
      />
    </div>
  );
}

/** 게이트웨이를 둘 수 있는 노드: 켜져 있고 witness나 유지보수 중이 아닌 것 */
function useChoices() {
  const nodes = useList("node");
  return (nodes.data ?? []).filter(
    (n) => !n.spec.witness && n.status.online && !n.spec.maintenance,
  );
}

/** 활성화, 또는 이미 켠 S3의 설정 수정 */
function S3Sheet({
  view,
  returnFocus,
  onClose,
}: {
  view: S3View | null;
  returnFocus?: RefObject<HTMLElement | null>;
  onClose(): void;
}) {
  const { t } = useTranslation();
  const id = useId();
  const perms = usePermissions();
  const queryClient = useQueryClient();
  const choices = useChoices();
  const uploaded = useTlsCertificates();
  const acme = useCertificates();
  const now = view?.settings;
  const [tried, setTried] = useState(false);
  const [first] = useState<S3Values>({
    host: now?.host ?? "",
    addresses: now?.addresses?.join(", ") ?? "",
    port: String(now?.port ?? 443),
    certificate: now?.certificate ? certKey(now.certificate) : "",
    nodes: [],
  });
  const [v, setV] = useState(first);
  const set = (patch: Partial<S3Values>) => setV((o) => ({ ...o, ...patch }));
  const errors = s3Errors(v);
  const certs = certChoices(uploaded.data ?? [], acme.data ?? [], perms, null, "s3");
  const known = v.certificate === "" || certs.some((c) => c.id === v.certificate);
  const text = (key: "host" | "addresses" | "port", placeholder?: string) => (
    <Field
      id={`${id}-${key}`}
      label={t(`buckets.s3.${key}`)}
      help={t(`buckets.s3.${key}Hint`)}
      error={tried ? errors[key] : undefined}
    >
      {(a11y) => (
        <Input
          id={`${id}-${key}`}
          autoComplete="off"
          placeholder={placeholder}
          value={v[key]}
          onChange={(e) => set({ [key]: e.target.value })}
          {...a11y}
        />
      )}
    </Field>
  );
  return (
    <CreateSheet
      title={t(now ? "buckets.s3.editTitle" : "buckets.s3.enable")}
      description={t(now ? "buckets.s3.editHint" : "buckets.s3.enableHint")}
      submitLabel={t(now ? "common.save" : "buckets.s3.enable")}
      returnFocus={returnFocus}
      onClose={onClose}
      onSubmit={async () => {
        setTried(true);
        if (Object.values(errors).some(Boolean)) {
          return false;
        }
        const settings = {
          host: v.host,
          addresses: addressList(v.addresses),
          port: Number(v.port),
        };
        const certificate = v.certificate === "" ? null : certRef(v.certificate);
        const change = {
          ...(v.host !== first.host && { host: settings.host }),
          ...(v.addresses !== first.addresses && { addresses: settings.addresses }),
          ...(v.port !== first.port && { port: settings.port }),
          ...(v.certificate !== first.certificate && { certificate }),
        };
        // 바꾼 것만 보낸다: 그사이 다른 관리자가 바꾼 설정을 되돌리지 않는다.
        if (now && Object.keys(change).length === 0) {
          return;
        }
        const task = await call(
          now
            ? api.PATCH("/ceph/s3", { body: change })
            : api.POST("/ceph/s3", {
                body: {
                  s3: { ...settings, ...(certificate && { certificate }) },
                  ...(v.nodes.length > 0 && { nodes: v.nodes }),
                },
              }),
        );
        trackTask(
          task,
          t(now ? "tasks.op.ceph-s3-set" : "tasks.op.ceph-s3-enable", { name: v.host }),
        );
        await queryClient.invalidateQueries({ queryKey: CEPH_KEY });
      }}
    >
      {text("host", "s3.example.com")}
      {text("addresses", "192.168.0.50/24, 192.168.0.51/24")}
      {text("port")}
      <Field
        id={`${id}-cert`}
        label={t("buckets.s3.certificate")}
        help={t("buckets.s3.certificateHint")}
      >
        {(a11y) => (
          <NativeSelect
            id={`${id}-cert`}
            className="w-full"
            value={v.certificate}
            onChange={(e) => set({ certificate: e.target.value })}
            {...a11y}
          >
            <NativeSelectOption value="">{t("buckets.s3.clusterCa")}</NativeSelectOption>
            {!known && (
              <NativeSelectOption value={v.certificate}>
                {t("buckets.s3.currentCertificate")}
              </NativeSelectOption>
            )}
            {certs.map((c) => (
              <NativeSelectOption key={c.id} value={c.id}>
                {`${c.name ?? c.id} (${c.names.join(", ")})`}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        )}
      </Field>
      {!now && (
        <fieldset className="flex flex-col gap-1.5">
          <legend className="mb-1 text-sm font-medium">{t("buckets.s3.gateways")}</legend>
          <p className="text-xs text-muted-foreground">{t("buckets.s3.gatewaysHint")}</p>
          {choices.map((n) => (
            <label key={n.id} className="flex items-center gap-2 text-sm">
              <input
                type="checkbox"
                checked={v.nodes.includes(n.name)}
                onChange={(e) =>
                  set({
                    nodes: e.target.checked
                      ? [...v.nodes, n.name]
                      : v.nodes.filter((x) => x !== n.name),
                  })
                }
              />
              {n.name}
            </label>
          ))}
        </fieldset>
      )}
    </CreateSheet>
  );
}

function GatewaySheet({
  view,
  returnFocus,
  onClose,
}: {
  view: S3View | null;
  returnFocus?: RefObject<HTMLElement | null>;
  onClose(): void;
}) {
  const { t } = useTranslation();
  const id = useId();
  const queryClient = useQueryClient();
  // 답하지 않는 게이트웨이의 노드는 다시 추가해 이어서 할 수 있다.
  const made = new Set(view?.gateways.filter((g) => g.state !== "silent").map((g) => g.node));
  const choices = useChoices().filter((n) => !made.has(n.id));
  const [picked, setPicked] = useState("");
  const node = choices.find((n) => n.name === picked)?.name ?? choices[0]?.name;
  return (
    <CreateSheet
      title={t("buckets.s3.addGateway")}
      description={t("buckets.s3.addGatewayHint")}
      submitLabel={t("buckets.s3.addGateway")}
      submitDisabled={!node}
      returnFocus={returnFocus}
      onClose={onClose}
      onSubmit={async () => {
        // 게이트웨이가 하나도 없으면 활성화가 도중에 멈춘 것이다. 같은 설정으로 다시 활성화해 멈춘 곳부터 잇는다.
        const task = await call(
          view && view.gateways.length === 0
            ? api.POST("/ceph/s3", { body: { s3: view.settings, nodes: [node!] } })
            : api.POST("/ceph/rgw", { body: { node: node! } }),
        );
        trackTask(task, t("tasks.op.ceph-rgw-add", { node }));
        await queryClient.invalidateQueries({ queryKey: CEPH_KEY });
      }}
    >
      {node ? (
        <Field id={`${id}-node`} label={t("common.node")}>
          {(a11y) => (
            <NativeSelect
              id={`${id}-node`}
              className="w-full"
              value={node}
              onChange={(e) => setPicked(e.target.value)}
              {...a11y}
            >
              {choices.map((n) => (
                <NativeSelectOption key={n.id} value={n.name}>
                  {n.name}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          )}
        </Field>
      ) : (
        <p className="text-sm text-muted-foreground">{t("buckets.s3.noNodes")}</p>
      )}
    </CreateSheet>
  );
}
