// ESXi 데이터스토어 원본(새 이전 작성기 — CX-10, 옛 `EsxiImportDialog`의 단계 대신): [원본] · [연결](호스트·사용자·비밀번호 →
// 연결하면 VM 목록, 처음 보는 인증서는 그 창 안에서 지문 확인) · [VM](데이터스토어의 VM) · [이름]. 만들기는 옛 대화상자 그대로
// `POST /vm-imports/esxi`이고, 화면은 같은 자리에서 대상 맞추기(`?import=`)로 넘어간다. 비밀번호는 값(메모리)에만 있고 요청
// 본문으로만 간다 — 탭 초안·요청 보기에는 없다.
import type { TFunction } from "i18next";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { api, ApiError, call } from "@/api/client";
import type { components } from "@/api/schema";
import type { Permissions } from "@/auth/permissions";
import { Field } from "@/components/Field";
import { Input } from "@/components/ui/input";
import { ChoiceList, PickerForm } from "@/composer/Choices";
import type { Problem } from "@/composer/problems";
import type { ComposerSpec, PickerProps } from "@/composer/types";
import { errorMessage } from "@/i18n/errors";
import {
  type ConnectionForm,
  esxiConnection,
  esxiImportName,
  importNameError,
  validateConnection,
} from "@/imports/imports";
import { formatMib } from "@/lib/format";
import { FIELDS, type FlowHost, sourcePanel } from "@/migrate/create/common";
import { sourceOf } from "@/migrate/sources";

type Schemas = components["schemas"];
type EsxiVm = Schemas["EsxiVm"];

/** 목록의 VM 한 줄. 키는 `데이터스토어/.vmx 경로`다. */
export interface EsxiRow {
  key: string;
  datastore: string;
  vm: EsxiVm;
}

/** 믿기로 한 인증서. 같은 호스트·포트로 다시 연결하면 지문을 함께 보낸다. */
interface Trusted {
  host: string;
  port: string;
  fingerprint: string;
}

export interface EsxiValues {
  conn: ConnectionForm;
  trusted: Trusted | null;
  /** 목록을 읽은(만들기에 쓸) 지문 */
  fingerprint: string;
  /** 지금 연결로 읽은 VM 목록(연결을 바꾸면 비움) */
  rows: EsxiRow[];
  browsed: boolean;
  chosen: string;
  name: string;
  /** 이름을 제안한 VM(고친 이름은 둔다) */
  namedFor: string;
}

export interface EsxiWorld {
  imports: readonly string[];
  /** 연결·가져오기가 도는 노드(접속한 노드) */
  node: string;
}

type P = PickerProps<EsxiValues, EsxiWorld>;
type EsxiRequest = Schemas["EsxiImportRequest"];

export function initialEsxi(): EsxiValues {
  return {
    conn: { host: "", port: "443", user: "", password: "", datacenter: "ha-datacenter" },
    trusted: null,
    fingerprint: "",
    rows: [],
    browsed: false,
    chosen: "",
    name: "",
    namedFor: "",
  };
}

/** 탭 초안에 남길 꼴: 읽은 목록은 다시 연결해 읽는다(비밀번호는 초안 저장이 뺀다) */
export function esxiForStorage(v: EsxiValues): EsxiValues {
  return { ...v, rows: [], browsed: false };
}

function hasCode(error: unknown, code: string): boolean {
  return error instanceof ApiError && error.code === code;
}

/** 서버가 `untrusted_certificate`의 details로 알려 준 지문 */
function offeredFingerprint(error: unknown): string | undefined {
  if (error instanceof ApiError && error.code === "untrusted_certificate") {
    const fingerprint = (error.details as { fingerprint?: unknown } | undefined)?.fingerprint;
    return typeof fingerprint === "string" ? fingerprint : undefined;
  }
  return undefined;
}

export function esxiProblems(v: EsxiValues, w: EsxiWorld): Problem[] {
  const out: Problem[] = [];
  if (!v.browsed) {
    out.push({
      at: "connection",
      key: "migrateCreate.esxi.errors.connect",
      level: "error",
      source: "browser",
    });
  } else if (!v.rows.some((r) => r.key === v.chosen && !r.vm.error)) {
    out.push({ at: "vm", key: "imports.errors.vm", level: "error", source: "browser" });
  }
  const name = importNameError(v.name, w.imports);
  if (name) {
    out.push({ at: "name", key: name, level: "error", source: "browser", field: "esxi-name" });
  }
  return out;
}

export function esxiRequest(v: EsxiValues): EsxiRequest {
  const row = v.rows.find((r) => r.key === v.chosen);
  return {
    name: v.name,
    connection: esxiConnection(v.conn, v.fingerprint),
    datastore: row?.datastore ?? "",
    vmx: row?.vm.vmx ?? "",
  };
}

function ConnectionPicker({ v, ctx, set, choose }: P) {
  const { t } = useTranslation();
  const [d, setD] = useState(v.conn);
  const [errors, setErrors] = useState<Record<string, string>>({});
  // 확인을 기다리는 지문
  const [offered, setOffered] = useState("");
  const [failure, setFailure] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const change = (patch: Partial<ConnectionForm>) => {
    setD((x) => ({ ...x, ...patch }));
    setOffered("");
  };

  async function browse(trust: string | undefined, trusted: Trusted | null) {
    setBusy(true);
    setFailure(null);
    try {
      const found = await call(
        api.POST("/vm-imports/esxi/browse", { body: esxiConnection(d, trust) }),
      );
      const rows = found.datastores.flatMap((ds) =>
        ds.vms.map((vm) => ({ key: `${ds.name}/${vm.vmx}`, datastore: ds.name, vm })),
      );
      choose({
        ...v,
        conn: d,
        trusted,
        fingerprint: trust ?? "",
        rows,
        browsed: true,
        chosen: rows.some((r) => r.key === v.chosen) ? v.chosen : "",
      });
    } catch (error) {
      const offer = offeredFingerprint(error);
      if (offer && !trust) {
        setOffered(offer);
      } else {
        setFailure(errorMessage(t, error));
      }
      // 고친 칸은 남긴다(읽은 목록은 버림). 인증서가 바뀌었으면 믿은 지문도 버린다.
      set({
        ...v,
        conn: d,
        rows: [],
        browsed: false,
        trusted: hasCode(error, "fingerprint_mismatch") ? null : trusted,
      });
    } finally {
      setBusy(false);
    }
  }

  function connect() {
    const found = validateConnection(d);
    setErrors(found);
    if (Object.keys(found).length > 0) {
      return;
    }
    // 같은 호스트·포트의 인증서를 이미 믿었으면 지문을 함께 보낸다.
    const same = v.trusted?.host === d.host.trim() && v.trusted.port === d.port;
    void browse(same ? v.trusted!.fingerprint : undefined, same ? v.trusted : null);
  }

  const text = (id: keyof ConnectionForm) => (
    <Field
      id={`esxi-${id}`}
      label={t(`migrateCreate.esxi.${id}`)}
      error={errors[id]}
      help={t(`migrateCreate.esxi.help.${id}`)}
    >
      {(a11y) => (
        <Input
          id={`esxi-${id}`}
          inputMode={id === "port" ? "numeric" : undefined}
          type={id === "password" ? "password" : undefined}
          autoComplete={id === "password" ? "new-password" : "off"}
          value={d[id]}
          disabled={busy}
          onChange={(e) => change({ [id]: e.target.value })}
          {...a11y}
        />
      )}
    </Field>
  );

  return (
    <PickerForm
      applyLabel={offered ? t("migrateCreate.esxi.trust") : t("migrateCreate.esxi.connect")}
      onApply={() => {
        if (busy) {
          return;
        }
        if (offered) {
          void browse(offered, { host: d.host.trim(), port: d.port, fingerprint: offered });
        } else {
          connect();
        }
      }}
    >
      <p className="text-xs text-muted-foreground">
        {t("migrateCreate.esxi.where", { node: ctx.world.node })}
      </p>
      <div className={FIELDS}>
        {text("host")}
        {text("port")}
        {text("user")}
        {text("password")}
        {text("datacenter")}
      </div>
      {offered && (
        <div role="status" className="flex flex-col gap-1 rounded-lg border p-2 text-sm">
          <p>{t("migrateCreate.esxi.untrusted", { host: d.host.trim() })}</p>
          <p className="text-xs text-muted-foreground">{t("migrateCreate.esxi.fingerprint")}</p>
          <code className="rounded bg-muted p-1.5 font-mono text-xs break-all">{offered}</code>
        </div>
      )}
      {busy && (
        <p role="status" className="text-sm text-muted-foreground">
          {t("migrateCreate.esxi.connecting")}
        </p>
      )}
      {failure && (
        <p role="alert" className="text-sm break-words text-destructive">
          {failure}
        </p>
      )}
    </PickerForm>
  );
}

function VmPicker({ v, choose }: P) {
  const { t } = useTranslation();
  const before = v.rows.find((r) => r.key === v.namedFor);
  const suggested = before ? esxiImportName(before.vm) : null;
  return (
    <ChoiceList
      label={t("migrateCreate.esxi.vms")}
      empty={t("migrateCreate.esxi.noVms")}
      choices={v.rows.map(({ key, datastore, vm }) => ({
        id: key,
        label: vm.name || vm.vmx,
        group: datastore,
        detail: vm.error
          ? undefined
          : t("migrateCreate.esxi.vmLine", {
              os: vm.guest_os,
              vcpus: vm.vcpus,
              memory: formatMib(vm.memory_mib),
              disks: vm.disks,
            }),
        warn: vm.locked ? t("migrateCreate.esxi.locked") : undefined,
        reason: vm.error ?? undefined,
        current: v.chosen === key,
        onChoose: () =>
          choose({
            ...v,
            chosen: key,
            // 이름은 비었거나 앞서 제안한 그대로일 때만 다시 제안한다(고친 이름은 둔다)
            ...(v.name === "" || v.name === suggested
              ? { name: esxiImportName(vm), namedFor: key }
              : {}),
          }),
      }))}
    />
  );
}

function NamePicker(p: P) {
  const { t } = useTranslation();
  const [name, setName] = useState(p.v.name);
  const error = importNameError(name, p.ctx.world.imports);
  return (
    <PickerForm onApply={() => p.choose({ ...p.v, name })}>
      <Field
        id="esxi-name"
        label={t("common.name")}
        error={(p.tried || name !== "") && error ? error : undefined}
        help={t("migrateCreate.esxi.help.name")}
      >
        {(a11y) => (
          <Input
            id="esxi-name"
            autoComplete="off"
            value={name}
            onChange={(e) => setName(e.target.value)}
            {...a11y}
          />
        )}
      </Field>
    </PickerForm>
  );
}

export function esxiSpec(
  t: TFunction,
  host: FlowHost,
  perms: Pick<Permissions, "has" | "reads">,
): ComposerSpec<EsxiValues, EsxiRequest, EsxiWorld> {
  return {
    id: "migration-esxi",
    title: () => t("migrations.wizard.title"),
    initial: () => (host.kept as EsxiValues | undefined) ?? initialEsxi(),
    cols: 2,
    panels: [
      sourcePanel(t, sourceOf("esxi")!, host, perms),
      {
        id: "connection",
        title: t("migrations.step.connect"),
        required: true,
        wide: true,
        at: { col: 1, row: 2 },
        summary: (v) =>
          v.browsed
            ? t("migrateCreate.esxi.connected", {
                user: v.conn.user,
                host: v.conn.host.trim(),
                count: v.rows.length,
              })
            : "",
        picker: (p) => <ConnectionPicker {...p} />,
      },
      {
        id: "vm",
        title: t("migrateCreate.esxi.vm"),
        required: true,
        wide: true,
        at: { col: 2, row: 2 },
        visible: (v) => v.browsed,
        summary: (v) => {
          const row = v.rows.find((r) => r.key === v.chosen);
          return row ? `${row.vm.name || row.vm.vmx} · ${row.datastore}` : "";
        },
        picker: (p) => <VmPicker {...p} />,
      },
      {
        id: "name",
        title: t("common.name"),
        required: true,
        at: { col: 1, row: 3 },
        summary: (v) => v.name,
        auto: (v) =>
          v.name !== "" && v.namedFor !== "" && v.rows.some((r) => r.key === v.namedFor)
            ? v.name === esxiImportName(v.rows.find((r) => r.key === v.namedFor)!.vm)
              ? t("migrateCreate.esxi.why")
              : null
            : null,
        picker: (p) => <NamePicker {...p} />,
      },
    ],
    problems: (v, ctx) => esxiProblems(v, ctx.world),
    request: (v) => esxiRequest(v),
    mask: (req) => ({
      ...req,
      connection: { ...req.connection, password: req.connection.password ? "••••••" : "" },
    }),
    submit: async (body) => {
      let imp;
      try {
        imp = await call(api.POST("/vm-imports/esxi", { body }));
      } catch (error) {
        // 이름이 겹치면 옛 대화상자처럼 이름 칸의 글로(인증서가 바뀐 것 등은 서버 오류 번역 그대로)
        throw hasCode(error, "name_taken") ? new Error(t("imports.errors.exists")) : error;
      }
      return {
        name: imp.name,
        href: `/migrations/-new?source=esxi&import=${encodeURIComponent(imp.name)}`,
      };
    },
    sentence: (v) => {
      const row = v.rows.find((r) => r.key === v.chosen);
      return t("migrateCreate.esxi.sentence", {
        vm: row ? row.vm.name || row.vm.vmx : "…",
        host: v.conn.host.trim() || "…",
        name: v.name || "…",
      });
    },
  };
}
