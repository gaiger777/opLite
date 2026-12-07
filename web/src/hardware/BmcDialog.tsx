// BMC 설정 대화상자(계획 82-6 §7.3, admin): 연결 방법(없음·Redfish·IPMI·펜싱 설정 사용), 호스트 안 IPMI·SMART 켜기, 무시할 부품,
// 저장된 설정으로 연결 시험, 지우기. 펜싱 대화상자(`NodeFenceDialog`)를 본뜨되 틀은 `FormDialog`(본문만 스크롤)다. 저장은 If-Match,
// 비밀번호는 비워 두면 보내지 않는다(서버가 같은 BMC면 저장된 것을 둔다 — 다른 BMC면 다시 받는다).
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Plus, X } from "lucide-react";
import { type RefObject, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { ApiError, call, useApi } from "@/api/client";
import type { components } from "@/api/schema";
import type { Node } from "@/api/types";
import { Field } from "@/components/Field";
import { FormDialog } from "@/components/FormDialog";
import { ListPending } from "@/components/ListPending";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { type HwBmcTest, MAX_IGNORE, TONE } from "@/hardware/model";
import { codeMessage, errorMessage } from "@/i18n/errors";

type View = components["schemas"]["NodeHardwareView"];
type Spec = components["schemas"]["NodeHardwareSpec"];
type Method = "none" | "redfish" | "ipmi" | "from_fence";
const METHODS: Method[] = ["none", "redfish", "ipmi", "from_fence"];

/** 대화상자의 입력(칸 이름은 `RedfishFence`·`IpmiFence`와 같은 뜻) */
export interface BmcForm {
  method: Method;
  url: string;
  address: string;
  port: string;
  user: string;
  password: string;
  system_id: string;
  ca_pem: string;
  insecure: boolean;
  lanplus: boolean;
  hasPassword: boolean;
  inband_ipmi: boolean;
  smart: boolean;
  ignore: string[];
  /** 전력 읽기 설정(계획 93-1 — 이 대화상자는 고치지 않고 그대로 다시 보낸다) */
  power?: Spec["power"];
}

export function formOf(view: View | null | undefined): BmcForm {
  const bmc = view?.bmc;
  return {
    method: bmc?.kind ?? "none",
    url: bmc?.kind === "redfish" ? bmc.url : "",
    address: bmc?.kind === "ipmi" ? bmc.address : "",
    port: bmc?.kind === "ipmi" ? String(bmc.port) : "623",
    user: bmc?.kind === "redfish" || bmc?.kind === "ipmi" ? bmc.user : "",
    password: "",
    system_id: bmc?.kind === "redfish" ? (bmc.system_id ?? "") : "",
    ca_pem: bmc?.kind === "redfish" ? (bmc.ca_pem ?? "") : "",
    insecure: bmc?.kind === "redfish" ? bmc.insecure : false,
    lanplus: bmc?.kind === "ipmi" ? bmc.lanplus : true,
    hasPassword: bmc?.kind === "redfish" || bmc?.kind === "ipmi" ? bmc.has_password : false,
    inband_ipmi: view?.inband_ipmi ?? true,
    smart: view?.smart ?? true,
    ignore: view?.ignore ?? [],
    ...(view?.power && { power: view.power }),
  };
}

/** 보낼 본문. 비밀번호는 넣었을 때만 싣는다(빼면 서버가 저장된 것을 둔다). */
export function specOf(f: BmcForm): Spec {
  const password = f.password !== "" ? { password: f.password } : {};
  const bmc: Spec["bmc"] =
    f.method === "redfish"
      ? {
          kind: "redfish",
          url: f.url.trim(),
          user: f.user.trim(),
          ...password,
          ...(f.system_id.trim() && { system_id: f.system_id.trim() }),
          ...(f.ca_pem.trim() && { ca_pem: f.ca_pem.trim() }),
          insecure: f.insecure,
        }
      : f.method === "ipmi"
        ? {
            kind: "ipmi",
            address: f.address.trim(),
            port: Number(f.port),
            user: f.user.trim(),
            ...password,
            lanplus: f.lanplus,
          }
        : f.method === "from_fence"
          ? { kind: "from_fence" }
          : undefined;
  return {
    ...(bmc && { bmc }),
    inband_ipmi: f.inband_ipmi,
    smart: f.smart,
    ignore: f.ignore,
    ...(f.power && { power: f.power }),
  };
}

/**
 * 저장된 것과 같은 BMC인지(서버 `same_target`과 같은 칸 — Redfish는 URL·사용자·CA·`insecure`, IPMI는 주소·포트·사용자).
 * 같을 때만 빈 비밀번호가 저장된 것을 쓴다.
 */
export function sameTarget(f: BmcForm, saved: BmcForm): boolean {
  if (f.method !== saved.method) return false;
  if (f.method === "redfish") {
    return (
      f.url.trim() === saved.url.trim() &&
      f.user.trim() === saved.user.trim() &&
      f.ca_pem.trim() === saved.ca_pem.trim() &&
      f.insecure === saved.insecure
    );
  }
  if (f.method === "ipmi") {
    return (
      f.address.trim() === saved.address.trim() &&
      Number(f.port) === Number(saved.port) &&
      f.user.trim() === saved.user.trim()
    );
  }
  return true;
}

/** 입력 오류(칸 → 번역 키). 저장된 비밀번호가 있는데 다른 BMC로 바꾸면 비밀번호를 다시 받는다. */
export function formErrors(f: BmcForm, saved?: BmcForm): Record<string, string> {
  const e: Record<string, string> = {};
  if (
    (f.method === "redfish" || f.method === "ipmi") &&
    f.password === "" &&
    f.hasPassword &&
    saved &&
    !sameTarget(f, saved)
  ) {
    e.password = "hardwareUi.bmc.passwordAgain";
  }
  if (f.method === "redfish") {
    if (!/^https?:\/\/\S+$/.test(f.url.trim())) e.url = "nodes.fence.errors.url";
    if (!f.user.trim()) e.user = "nodes.fence.errors.required";
  }
  if (f.method === "ipmi") {
    if (!f.address.trim()) e.address = "nodes.fence.errors.required";
    const port = Number(f.port);
    if (!Number.isInteger(port) || port < 1 || port > 65535) e.port = "nodes.fence.errors.port";
    if (!f.user.trim()) e.user = "nodes.fence.errors.required";
  }
  return e;
}

export const settingsKey = (node: string) => ["node-hardware-settings", node] as const;

export function BmcDialog({
  node,
  onClose,
  returnFocus,
}: {
  node: Node;
  onClose(): void;
  returnFocus?: RefObject<HTMLElement | null>;
}) {
  const api = useApi();
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const key = settingsKey(node.id);
  const saved = useQuery({
    queryKey: key,
    queryFn: () =>
      call(api.GET("/nodes/{key}/hardware-settings", { params: { path: { key: node.id } } })),
  });
  // 고친 폼과 처음 고칠 때의 판(If-Match — 그 뒤 다시 받아도 고친 바탕의 판으로 저장해 남의 저장을 덮지 않는다)
  const [edited, setEdited] = useState<{ form: BmcForm; revision: number | undefined } | null>(
    null,
  );
  const [errors, setErrors] = useState<Record<string, string>>({});
  const [ignoreText, setIgnoreText] = useState("");
  const [ignoreError, setIgnoreError] = useState<string | undefined>();
  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const [test, setTest] = useState<HwBmcTest | null>(null);

  const view = saved.data;
  const base = formOf(view);
  const form = edited?.form ?? base;
  // 저장된 비밀번호를 그대로 쓸 수 있는지(같은 방식·주소·사용자일 때만)
  const keeps = form.hasPassword && sameTarget(form, base);
  const set = (patch: Partial<BmcForm>) => {
    setEdited({ form: { ...form, ...patch }, revision: edited ? edited.revision : view?.revision });
    setTest(null);
  };

  async function submit(): Promise<boolean> {
    const found = formErrors(form, base);
    setErrors(found);
    if (Object.keys(found).length > 0) return false;
    const updated = await call(
      api.PUT("/nodes/{key}/hardware-settings", {
        params: {
          path: { key: node.id },
          header: edited?.revision !== undefined ? { "If-Match": edited.revision } : {},
        },
        body: specOf(form),
      }),
    );
    queryClient.setQueryData(key, updated);
    toast.success(t("hardwareUi.bmc.saved", { name: node.name }));
    return true;
  }

  async function run(action: () => Promise<void>) {
    setBusy(true);
    setActionError(null);
    try {
      await action();
    } catch (err) {
      setActionError(
        err instanceof ApiError
          ? codeMessage(t, err.code, err.message, "hardwareUi.bmc.errors")
          : errorMessage(t, err),
      );
    } finally {
      setBusy(false);
    }
  }

  const check = () =>
    run(async () => {
      setTest(
        (await call(
          api.POST("/nodes/{key}/hardware-settings/test", { params: { path: { key: node.id } } }),
        )) as HwBmcTest,
      );
    });

  const remove = () =>
    run(async () => {
      await call(
        api.DELETE("/nodes/{key}/hardware-settings", {
          params: { path: { key: node.id }, header: { "If-Match": view!.revision } },
        }),
      );
      await queryClient.invalidateQueries({ queryKey: key });
      toast.success(t("hardwareUi.bmc.removed", { name: node.name }));
      onClose();
    });

  function addIgnore() {
    const id = ignoreText.trim();
    if (!id) return;
    if (form.ignore.includes(id)) {
      setIgnoreError("hardwareUi.bmc.ignoreDup");
      return;
    }
    setIgnoreError(undefined);
    set({ ignore: [...form.ignore, id] });
    setIgnoreText("");
  }

  const id = (field: string) => `bmc-${field}`;
  const text = (
    field: "url" | "address" | "port" | "user" | "system_id",
    label: string,
    help?: string,
  ) => (
    <Field id={id(field)} label={label} error={errors[field]} help={help}>
      {(a11y) => (
        <Input
          id={id(field)}
          autoComplete="off"
          inputMode={field === "port" ? "numeric" : undefined}
          value={form[field]}
          onChange={(e) => set({ [field]: e.target.value })}
          {...a11y}
        />
      )}
    </Field>
  );
  const password = (
    <Field
      id={id("password")}
      label={t("nodes.fence.password")}
      help={keeps ? t("hardwareUi.bmc.passwordHelp") : undefined}
      error={errors.password}
    >
      {(a11y) => (
        <Input
          id={id("password")}
          type="password"
          autoComplete="new-password"
          placeholder={keeps ? t("hardwareUi.bmc.passwordSaved") : undefined}
          value={form.password}
          onChange={(e) => set({ password: e.target.value })}
          {...a11y}
        />
      )}
    </Field>
  );
  const check1 = (
    field: "insecure" | "lanplus" | "inband_ipmi" | "smart",
    label: string,
    help?: string,
  ) => (
    <div className="flex items-start gap-2">
      <Checkbox
        id={id(field)}
        checked={form[field]}
        onCheckedChange={(v) => set({ [field]: v === true })}
        aria-describedby={help ? `${id(field)}-hint` : undefined}
        className="mt-0.5"
      />
      <div className="flex flex-col gap-0.5">
        <Label htmlFor={id(field)}>{label}</Label>
        {help && (
          <p id={`${id(field)}-hint`} className="text-xs text-muted-foreground">
            {help}
          </p>
        )}
      </div>
    </div>
  );
  const fenceKind = view?.bmc?.kind === "from_fence" ? view.bmc.method : undefined;
  // 저장된 BMC가 있고 고친 것이 없을 때만 시험한다(시험은 저장된 설정으로 읽는다).
  const canTest = !!view?.bmc && edited === null;

  return (
    <FormDialog
      size="lg"
      title={t("hardwareUi.bmc.title", { name: node.name })}
      description={t("hardwareUi.bmc.description")}
      submitLabel={t("common.save")}
      submitDisabled={edited === null || busy}
      returnFocus={returnFocus}

      onClose={onClose}
      onSubmit={submit}
    >
      {saved.isPending || saved.isError ? (
        <ListPending error={saved.error} />
      ) : (
        <>
          {actionError && (
            <p role="alert" className="text-sm text-destructive">
              {actionError}
            </p>
          )}
          <Field id={id("method")} label={t("hardwareUi.bmc.method")}>
            <NativeSelect
              id={id("method")}
              value={form.method}
              onChange={(e) => {
                setErrors({});
                set({ method: e.target.value as Method });
              }}
            >
              {METHODS.map((m) => (
                <NativeSelectOption key={m} value={m}>
                  {t(`hardwareUi.bmc.methods.${m}`)}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          </Field>
          {form.method === "from_fence" && (
            <div
              role="note"
              className="flex flex-col gap-1 rounded-md border border-warning/50 bg-warning-soft px-3 py-2 text-sm text-warning-fg"
            >
              <p>{t("hardwareUi.bmc.fromFenceWarn")}</p>
              {fenceKind && edited === null && (
                <p className="text-xs">
                  {t("hardwareUi.bmc.fromFenceMethod", {
                    kind: t(`nodes.fence.kinds.${fenceKind}`),
                  })}
                </p>
              )}
            </div>
          )}
          {form.method === "redfish" && (
            <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
              <div className="sm:col-span-2">
                {text("url", t("nodes.fence.url"), t("help.nodes.fence.url"))}
              </div>
              {text("user", t("nodes.fence.user"))}
              {password}
              {text("system_id", t("nodes.fence.systemId"), t("nodes.fence.systemIdHint"))}
              <div className="sm:col-span-2">
                <Field
                  id={id("ca_pem")}
                  label={t("nodes.fence.caPem")}
                  help={t("help.nodes.fence.caPem")}
                >
                  {(a11y) => (
                    <textarea
                      id={id("ca_pem")}
                      rows={3}
                      spellCheck={false}
                      autoComplete="off"
                      value={form.ca_pem}
                      onChange={(e) => set({ ca_pem: e.target.value })}
                      className="w-full min-w-0 rounded-lg border border-input bg-transparent px-2.5 py-1 font-mono text-xs break-all outline-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 disabled:opacity-50 dark:bg-input/30"
                      {...a11y}
                    />
                  )}
                </Field>
              </div>
              {check1("insecure", t("nodes.fence.insecure"))}
            </div>
          )}
          {form.method === "ipmi" && (
            <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
              {text("address", t("nodes.fence.address"), t("help.nodes.fence.address"))}
              {text("port", t("nodes.fence.port"))}
              {text("user", t("nodes.fence.user"))}
              {password}
              {check1("lanplus", t("nodes.fence.lanplus"))}
            </div>
          )}
          <div className="flex flex-col gap-3 border-t pt-4">
            {check1("inband_ipmi", t("hardwareUi.bmc.inband"), t("hardwareUi.bmc.inbandHint"))}
            {check1("smart", t("hardwareUi.bmc.smart"), t("hardwareUi.bmc.smartHint"))}
          </div>
          <div className="flex flex-col gap-2 border-t pt-4">
            <Field
              id={id("ignore")}
              label={t("hardwareUi.bmc.ignore")}
              help={t("hardwareUi.bmc.ignoreHint")}
              error={form.ignore.length >= MAX_IGNORE ? "hardwareUi.bmc.ignoreFull" : ignoreError}
            >
              {(a11y) => (
                <div className="flex gap-2">
                  <Input
                    id={id("ignore")}
                    autoComplete="off"
                    maxLength={64}
                    placeholder={t("hardwareUi.bmc.ignorePlaceholder")}
                    value={ignoreText}
                    disabled={form.ignore.length >= MAX_IGNORE}
                    onChange={(e) => {
                      setIgnoreText(e.target.value);
                      setIgnoreError(undefined);
                    }}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") {
                        e.preventDefault();
                        addIgnore();
                      }
                    }}
                    {...a11y}
                  />
                  <Button
                    type="button"
                    variant="outline"
                    disabled={!ignoreText.trim() || form.ignore.length >= MAX_IGNORE}
                    onClick={addIgnore}
                  >
                    <Plus />
                    {t("hardwareUi.bmc.ignoreAdd")}
                  </Button>
                </div>
              )}
            </Field>
            {form.ignore.length > 0 && (
              <ul aria-label={t("hardwareUi.bmc.ignore")} className="flex flex-wrap gap-1.5">
                {form.ignore.map((part) => (
                  <li
                    key={part}
                    className="inline-flex h-6 items-center gap-1 rounded-full bg-muted pr-0.5 pl-2.5 text-xs font-medium"
                  >
                    {part}
                    <Button
                      type="button"
                      variant="ghost"
                      size="icon-xs"
                      className="rounded-full"
                      aria-label={t("hardwareUi.bmc.ignoreRemove", { id: part })}
                      onClick={() => set({ ignore: form.ignore.filter((p) => p !== part) })}
                    >
                      <X />
                    </Button>
                  </li>
                ))}
              </ul>
            )}
          </div>
          {(view?.bmc || view?.revision !== undefined) && (
            <div className="flex flex-col gap-2 border-t pt-4">
              <div className="flex flex-wrap items-center gap-2">
                {view?.bmc && (
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    disabled={busy || !canTest}
                    onClick={() => void check()}
                  >
                    {busy ? t("hardwareUi.bmc.testing") : t("hardwareUi.bmc.test")}
                  </Button>
                )}
                {view?.revision !== undefined && (
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    className="text-destructive"
                    disabled={busy}
                    onClick={() => void remove()}
                  >
                    {t("hardwareUi.bmc.remove")}
                  </Button>
                )}
              </div>
              {view?.bmc && (
                <p className="text-xs text-muted-foreground">{t("hardwareUi.bmc.testSaved")}</p>
              )}
              {test && <TestResult test={test} />}
            </div>
          )}
        </>
      )}
    </FormDialog>
  );
}

/** 연결 시험 결과: 닿음/안 닿음 · 전체 단계 · 전원 · 오류(일반 이유) */
function TestResult({ test }: { test: HwBmcTest }) {
  const { t } = useTranslation();
  return (
    <div
      role="status"
      aria-label={t("hardwareUi.bmc.testResult")}
      className="flex flex-col gap-1.5 rounded-md border px-3 py-2 text-sm"
    >
      <p className="flex flex-wrap items-center gap-2">
        <StatusChip tone={test.reachable ? "success" : "danger"}>
          {t(test.reachable ? "hardwareUi.bmc.reachable" : "hardwareUi.bmc.unreachable")}
        </StatusChip>
        <span className="text-xs text-muted-foreground">
          {t(`hardwareUi.source.${test.kind}`)} · {t("hardwareUi.bmc.testBy", { node: test.node })}
        </span>
      </p>
      {test.health && (
        <p className="flex items-center gap-2">
          <span className="text-muted-foreground">{t("hardwareUi.bmc.testHealth")}</span>
          <StatusChip tone={TONE[test.health]}>{t(`hardware.health.${test.health}`)}</StatusChip>
        </p>
      )}
      {test.power && (
        <p>
          <span className="text-muted-foreground">{t("hardwareUi.bmc.testPower")}</span>{" "}
          {test.power}
        </p>
      )}
      {test.error && (
        <p className="break-all text-destructive">
          <span className="text-muted-foreground">{t("hardwareUi.bmc.testError")}</span>{" "}
          {test.error}
        </p>
      )}
    </div>
  );
}
