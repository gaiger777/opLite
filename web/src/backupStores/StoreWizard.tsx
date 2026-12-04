import { useQueryClient } from "@tanstack/react-query";
import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import type { Weekday } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { PolicyConfirmDialog } from "@/backups/BackupGuard";
import { backupPools } from "@/backups/backups";
import { WEEKDAYS } from "@/backups/jobs";
import { RecoveryKeyView } from "@/backupStores/RecoveryKey";
import {
  checkStoreStep,
  createBodyOf,
  emptyStoreForm,
  type EncryptionChoice,
  refreshStores,
  type StoreForm,
  type VerifyMode,
  type WizardStep,
} from "@/backupStores/stores";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { FormSection } from "@/components/CreateSheet";
import { Field } from "@/components/Field";
import { InfoButton } from "@/components/InfoButton";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { Sheet, SheetContent, SheetDescription, SheetTitle } from "@/components/ui/sheet";
import { errorMessage } from "@/i18n/errors";
import { trackTask } from "@/tasks/tasks";

export const TEXTAREA =
  "w-full min-w-0 rounded-lg border border-input bg-transparent px-2.5 py-1 font-mono text-xs break-all outline-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 disabled:opacity-50 dark:bg-input/30";

/** 요일 칸들(비면 매일) */
export function DaysField({
  id,
  legend,
  days,
  onChange,
}: {
  id: string;
  legend: string;
  days: Weekday[];
  onChange(days: Weekday[]): void;
}) {
  const { t } = useTranslation();
  return (
    <fieldset className="flex flex-col gap-1.5">
      <legend className="mb-1.5 text-sm font-medium">{legend}</legend>
      <div className="flex flex-wrap gap-3">
        {WEEKDAYS.map((day) => (
          <div key={day} className="flex items-center gap-1.5">
            <Checkbox
              id={`${id}-${day}`}
              checked={days.includes(day)}
              onCheckedChange={(on) =>
                onChange(on === true ? [...days, day] : days.filter((d) => d !== day))
              }
            />
            <Label htmlFor={`${id}-${day}`}>{t(`backupJobs.day.${day}`)}</Label>
          </div>
        ))}
      </div>
      <p className="text-xs text-muted-foreground">{t("backupJobs.daysHint")}</p>
    </fieldset>
  );
}

/**
 * 불변 정책 날 수 칸(계획 78 — 마법사 ③과 설정 대화상자): 비면 끔. 정책은 늘리기만 되므로 지금 값(`current`)보다 작게
 * 고르지 못하고(`min`), 줄일 수 없다는 경고를 늘 보인다.
 */
export function ImmutableField({
  id,
  value,
  current,
  error,
  onChange,
}: {
  id: string;
  value: string;
  current?: number;
  error?: string;
  onChange(value: string): void;
}) {
  const { t } = useTranslation();
  return (
    <div className="flex flex-col gap-1.5">
      <Field
        id={id}
        label={t("backupStores.immutable")}
        error={error}
        errorValues={current !== undefined ? { days: String(current) } : undefined}
        help={t(
          current !== undefined ? "help.backupStores.immutableSet" : "help.backupStores.immutable",
          { days: current },
        )}
        info="backupStores.immutable"
      >
        {(a11y) => (
          <Input
            id={id}
            type="number"
            inputMode="numeric"
            min={current ?? 1}
            max={3650}
            placeholder={t("backupStores.immutablePlaceholder")}
            value={value}
            onChange={(e) => onChange(e.target.value)}
            {...a11y}
          />
        )}
      </Field>
      <p className="rounded-md border border-warning/40 bg-warning-soft px-3 py-2 text-xs text-warning-fg">
        {t("backups.policy.warning")}
      </p>
    </div>
  );
}

/** 검증 정책 칸(마법사 ③과 설정 대화상자가 함께 쓴다) */
export function VerifyFields({
  id,
  form,
  errors,
  onChange,
}: {
  id: string;
  form: Pick<
    StoreForm,
    "verify" | "verifyAt" | "verifyDays" | "reverifyDays" | "verifyMode" | "verifyNew"
  >;
  errors: Record<string, string>;
  onChange(part: Partial<StoreForm>): void;
}) {
  const { t } = useTranslation();
  return (
    <>
      <div className="flex items-center gap-2">
        <Checkbox
          id={`${id}-on`}
          checked={form.verify}
          onCheckedChange={(on) => onChange({ verify: on === true })}
        />
        <Label htmlFor={`${id}-on`}>{t("backupStores.verifyScheduled")}</Label>
      </div>
      {form.verify && (
        <>
          <Field
            id={`${id}-at`}
            label={t("backupStores.verifyAt")}
            error={errors.verifyAt}
            help={t("backupJobs.atHint")}
          >
            {(a11y) => (
              <Input
                id={`${id}-at`}
                placeholder="06:00"
                value={form.verifyAt}
                onChange={(e) => onChange({ verifyAt: e.target.value })}
                {...a11y}
              />
            )}
          </Field>
          <DaysField
            id={`${id}-day`}
            legend={t("backupStores.verifyDays")}
            days={form.verifyDays}
            onChange={(verifyDays) => onChange({ verifyDays })}
          />
          <Field
            id={`${id}-reverify`}
            label={t("backupStores.reverifyDays")}
            error={errors.reverifyDays}
            help={t("backupStores.reverifyHint")}
          >
            {(a11y) => (
              <Input
                id={`${id}-reverify`}
                inputMode="numeric"
                value={form.reverifyDays}
                onChange={(e) => onChange({ reverifyDays: e.target.value })}
                {...a11y}
              />
            )}
          </Field>
          <Field
            id={`${id}-mode`}
            label={t("backupStores.verifyMode")}
            help={t("help.backupStores.verifyMode")}
          >
            {(a11y) => (
              <NativeSelect
                id={`${id}-mode`}
                className="w-full"
                value={form.verifyMode}
                onChange={(e) => onChange({ verifyMode: e.target.value as VerifyMode })}
                {...a11y}
              >
                {(["full", "metadata"] as const).map((mode) => (
                  <NativeSelectOption key={mode} value={mode}>
                    {t(`backupStores.mode.${mode}`)}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
            )}
          </Field>
          <div className="flex items-center gap-2">
            <Checkbox
              id={`${id}-new`}
              checked={form.verifyNew}
              onCheckedChange={(on) => onChange({ verifyNew: on === true })}
            />
            <Label htmlFor={`${id}-new`}>{t("backupStores.verifyNew")}</Label>
          </div>
        </>
      )}
    </>
  );
}

/**
 * 저장소 만들기(설계 §14 웹, 계획 85-6 — 단계 셋을 옆 서랍의 구획 셋으로): ① 저장 위치(백업 풀 / S3 끝점·버킷·자격 증명·CA,
 * 읽기 전용 붙이기) ② 암호화(끔·새 키·가져오기 — 복구 키 또는 escrow 암호 문구) ③ 정리·검증 일정 → 만들기 → 새 키면 같은 서랍에
 * 복구 키 — 인쇄·복사, "저장했습니다"를 확인하기 전에는 닫히지 않는다. 단추 줄은 서랍 아래에 붙어 칸을 덮지 않는다. 연결은 만든
 * 뒤 초기화 Task와 서랍의 "연결 확인"이 본다(만들기 전에 확인할 API는 없다 — 서버가 닿으면 만들기가 미리 확인해 400·409로
 * 돌려준다).
 */
export function StoreWizard({ taken, onClose }: { taken: string[]; onClose(): void }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const pools = backupPools(useList("storage-pool").data ?? []);
  const [initial] = useState<StoreForm>(() => emptyStoreForm(pools[0]?.name ?? ""));
  const [form, setForm] = useState<StoreForm>(initial);
  // 바뀐 폼을 Esc·바깥 누름·×로 닫으면 버릴지 묻는다(`CreateSheet`와 같다 — "취소" 단추는 묻지 않는다)
  const [asking, setAsking] = useState(false);
  const [errors, setErrors] = useState<Record<string, string>>({});
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [created, setCreated] = useState<{
    name: string;
    fingerprint?: string;
    key: string;
  } | null>(null);
  const [saved, setSaved] = useState(false);
  const [nag, setNag] = useState(false);
  // 불변 정책을 켜고 만들면 저장소 이름을 치는 확인을 한 번 더(되돌릴 수 없다 — 리뷰 1 웹 중요 1)
  const [confirmPolicy, setConfirmPolicy] = useState(false);
  const formRef = useRef<HTMLFormElement>(null);
  const lockPolicy = usePermissions().has("backup.lock");
  const change = (part: Partial<StoreForm>) => setForm((f) => ({ ...f, ...part }));
  // 고르지 않았으면 첫 백업 풀(목록이 늦게 와도)
  const chosen = { ...form, pool: form.pool || pools[0]?.name || "" };

  function create() {
    const found = Object.assign(
      {},
      ...SECTIONS.map((step) => checkStoreStep(chosen, step, taken)),
    ) as Record<string, string>;
    setErrors(found);
    if (Object.keys(found).length > 0) {
      // 오류가 그려진 뒤 첫 틀린 칸으로(구획이 여럿이라 화면 밖에 있을 수 있다). 고를 칸이 없는 오류(백업 풀 없음)는 그 글로
      // 스크롤만 한다.
      setTimeout(() => {
        const field = formRef.current?.querySelector<HTMLElement>(
          'input[aria-invalid="true"], select[aria-invalid="true"], textarea[aria-invalid="true"]',
        );
        if (field) {
          field.focus();
        } else {
          formRef.current?.querySelector('[role="alert"]')?.scrollIntoView?.({ block: "nearest" });
        }
      });
      return;
    }
    if (!chosen.readOnly && chosen.immutableDays.trim() !== "") {
      setConfirmPolicy(true);
      return;
    }
    void send();
  }

  async function send() {
    setBusy(true);
    setError(null);
    let result;
    try {
      result = await call(api.POST("/backup-stores", { body: createBodyOf(chosen) }));
    } catch (err) {
      setError(errorMessage(t, err));
      setBusy(false);
      return;
    }
    // 저장소는 이미 있다 — 한 번만 오는 복구 키를 먼저 보이고(설계 §9.4), Task 따라가기·목록 다시 읽기는 그 뒤에 한다.
    setBusy(false);
    if (result.recovery_key) {
      setCreated({
        name: chosen.name,
        fingerprint: result.store.spec.encryption?.fingerprint,
        key: result.recovery_key,
      });
    } else {
      toast.success(t("backupStores.created", { name: chosen.name }));
      onClose();
    }
    trackTask(result.task, t("tasks.op.backup-store-init", { target: chosen.name }));
    void refreshStores(queryClient);
  }

  /** "취소" 단추: 묻지 않고 닫는다 */
  function close() {
    // 복구 키는 이때 한 번만 보인다(설계 §9.4) — 저장했다고 확인하기 전에는 닫지 않는다.
    if (created && !saved) {
      setNag(true);
      return;
    }
    if (!busy) {
      onClose();
    }
  }

  /** Esc·바깥 누름·×: 복구 키 잠금이 먼저, 그다음 바뀐 폼이면 버릴지 묻는다 */
  function requestClose() {
    if (created && !saved) {
      setNag(true);
      return;
    }
    if (busy) {
      return;
    }
    if (!created && JSON.stringify(form) !== JSON.stringify(initial)) {
      setAsking(true);
      return;
    }
    onClose();
  }

  return (
    <Sheet open onOpenChange={(open) => !open && requestClose()}>
      <SheetContent data-slot="create-sheet" size={created ? "lg" : "full"} className="gap-0">
        <form
          ref={formRef}
          noValidate
          className="flex min-h-0 flex-1 flex-col"
          onSubmit={(e) => {
            e.preventDefault();
            if (!created) {
              create();
            }
          }}
        >
          <div className="flex shrink-0 flex-col gap-1 border-b px-5 py-4 pr-12">
            <SheetTitle className="text-base font-semibold">
              {t("backupStores.createTitle")}
            </SheetTitle>
            <SheetDescription className="text-[13px]">
              {t("backupStores.createDescription")}
            </SheetDescription>
          </div>
          <div
            data-slot="create-sheet-body"
            className="@container min-h-0 flex-1 overflow-y-auto px-5 py-4"
          >
            {created ? (
              <div className="flex flex-col gap-4">
                <RecoveryKeyView
                  store={created.name}
                  fingerprint={created.fingerprint}
                  recoveryKey={created.key}
                  saved={saved}
                  onSavedChange={(on) => {
                    setSaved(on);
                    setNag(false);
                  }}
                />
                {nag && (
                  <p role="alert" className="text-sm text-destructive">
                    {t("backupStores.key.confirmFirst")}
                  </p>
                )}
              </div>
            ) : (
              // 넓은 서랍에 구획 셋을 나란히(예전 단계 셋) — 각 칸은 제 폭을 보고 칸을 한 줄로 둔다
              <fieldset
                disabled={busy}
                className="grid min-w-0 gap-6 @[70rem]:grid-cols-3 @[70rem]:items-start [&>*]:flex [&>*]:min-w-0 [&>*]:flex-col [&>*]:gap-6 [&>*]:@container"
              >
                <div>
                  <FormSection title={t("backupStores.section.backend")}>
                    <BackendStep
                      form={chosen}
                      pools={pools.map((p) => p.name)}
                      errors={errors}
                      onChange={change}
                    />
                  </FormSection>
                </div>
                <div>
                  <FormSection
                    title={t("backupStores.encryption")}
                    actions={
                      <InfoButton
                        topic="backupStores.encryption"
                        label={t("backupStores.encryption")}
                      />
                    }
                  >
                    <EncryptionStep form={chosen} errors={errors} onChange={change} />
                  </FormSection>
                  {/* 읽기 전용으로 붙인 저장소는 백업을 지우지 않는다 — 정책은 주인 클러스터가 정한다. 정책은 루트 `backup.lock`이다. */}
                  {!chosen.readOnly && lockPolicy && (
                    <FormSection title={t("backupStores.section.lock")}>
                      <ImmutableField
                        id="store-immutable"
                        value={chosen.immutableDays}
                        error={errors.immutableDays}
                        onChange={(immutableDays) => change({ immutableDays })}
                      />
                    </FormSection>
                  )}
                </div>
                <div>
                  <FormSection
                    title={t("backupStores.section.schedule")}
                    description={t("backupStores.scheduleHint")}
                  >
                    <ScheduleStep form={chosen} errors={errors} onChange={change} />
                  </FormSection>
                </div>
              </fieldset>
            )}
          </div>
          {/* 보내기 오류는 스크롤 밖에(본문을 내려 둔 채 만들어도 보인다) */}
          {error && (
            <p
              role="alert"
              className="shrink-0 border-t bg-danger-soft px-5 py-2 text-sm text-danger-fg"
            >
              {error}
            </p>
          )}
          <div
            data-slot="create-sheet-footer"
            className="flex shrink-0 items-center justify-end gap-2 border-t bg-popover px-5 py-3"
          >
            {created ? (
              <Button
                type="button"
                disabled={!saved}
                onClick={() => {
                  toast.success(t("backupStores.created", { name: created.name }));
                  onClose();
                }}
              >
                {t("backupStores.done")}
              </Button>
            ) : (
              <>
                <Button type="button" variant="outline" disabled={busy} onClick={close}>
                  {t("common.cancel")}
                </Button>
                <Button type="submit" disabled={busy}>
                  {t("common.create")}
                </Button>
              </>
            )}
          </div>
        </form>
        <ConfirmDialog
          open={asking}
          onOpenChange={setAsking}
          title={t("forms.discardTitle")}
          description={t("forms.discardDescription")}
          confirmLabel={t("forms.discard")}
          onConfirm={async () => onClose()}
        />
        {confirmPolicy && (
          <PolicyConfirmDialog
            open
            target={{ kind: "store", name: chosen.name }}
            days={Number(chosen.immutableDays.trim())}
            onOpenChange={setConfirmPolicy}
            onConfirm={async () => {
              void send();
            }}
          />
        )}
      </SheetContent>
    </Sheet>
  );
}

/** 서랍의 구획 셋(만들기 전에 모두 본다) */
const SECTIONS = ["backend", "encryption", "schedule"] as const satisfies readonly WizardStep[];

interface StepProps {
  form: StoreForm;
  errors: Record<string, string>;
  onChange(part: Partial<StoreForm>): void;
}

/** ① 이름과 백엔드 */
function BackendStep({ form, pools, errors, onChange }: StepProps & { pools: string[] }) {
  const { t } = useTranslation();
  const [advancedOpen, setAdvancedOpen] = useState(false);
  const advancedError = ["region", "prefix", "caPem"].some((key) => errors[key]);
  const text = (
    id: string,
    key: keyof StoreForm,
    label: string,
    extra: { hint?: string; placeholder?: string; type?: string; info?: string } = {},
  ) => (
    <Field id={id} label={label} error={errors[key]} help={extra.hint} info={extra.info}>
      {(a11y) => (
        <Input
          id={id}
          type={extra.type}
          // 비밀번호 칸의 `off`는 Chromium이 무시하고 로그인 암호를 채운다 — 새 비밀로 두고, 나머지 칸은 암호 관리자가 보지 않게.
          autoComplete={extra.type === "password" ? "new-password" : "off"}
          {...(extra.type !== "password" && { "data-1p-ignore": "", "data-lpignore": "true" })}
          placeholder={extra.placeholder}
          value={form[key] as string}
          onChange={(e) => onChange({ [key]: e.target.value })}
          {...a11y}
        />
      )}
    </Field>
  );
  return (
    <>
      {text("store-name", "name", t("common.name"), { hint: t("help.backupStores.name") })}
      <Field
        id="store-backend"
        label={t("backupStores.backend")}
        help={t("help.backupStores.backend")}
        info="backupStores.backend"
      >
        {(a11y) => (
          <NativeSelect
            id="store-backend"
            className="w-full"
            value={form.backend}
            onChange={(e) => onChange({ backend: e.target.value as StoreForm["backend"] })}
            {...a11y}
          >
            <NativeSelectOption value="pool">
              {t("backupStores.backendKind.pool")}
            </NativeSelectOption>
            <NativeSelectOption value="s3">{t("backupStores.backendKind.s3")}</NativeSelectOption>
          </NativeSelect>
        )}
      </Field>
      {form.backend === "pool" ? (
        pools.length === 0 ? (
          // 고를 풀이 없으면 "다음"이 막힌 까닭을 여기서 보인다.
          <p
            role={errors.pool ? "alert" : undefined}
            className={`text-sm ${errors.pool ? "text-destructive" : "text-muted-foreground"}`}
          >
            {t("backups.noPools")}
          </p>
        ) : (
          <Field
            id="store-pool"
            label={t("backups.pool")}
            error={errors.pool}
            help={t("backupStores.poolHint")}
          >
            {(a11y) => (
              <NativeSelect
                id="store-pool"
                className="w-full"
                value={form.pool}
                onChange={(e) => onChange({ pool: e.target.value })}
                {...a11y}
              >
                {pools.map((p) => (
                  <NativeSelectOption key={p} value={p}>
                    {p}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
            )}
          </Field>
        )
      ) : (
        <>
          {text("store-endpoint", "endpoint", t("backupStores.endpoint"), {
            placeholder: "https://s3.example.com",
            hint: t("backupStores.endpointHint"),
          })}
          {text("store-bucket", "bucket", t("backupStores.bucket"), {
            hint: t("help.backupStores.bucket"),
          })}
          {text("store-access-key", "accessKeyId", t("backupStores.accessKeyId"), {
            hint: t("help.backupStores.accessKeyId"),
          })}
          {text("store-secret-key", "secretKey", t("backupStores.secretKey"), {
            type: "password",
            hint: t("backupStores.secretHint"),
          })}
          {/* 자주 바꾸지 않는 S3 칸(리전·접두사·경로 방식·CA)은 접어 둔다 — 틀린 칸이 있으면 펴진다(85-6 리뷰 1) */}
          <details
            open={advancedOpen || advancedError}
            onToggle={(e) => setAdvancedOpen(e.currentTarget.open)}
            className="rounded-md border px-3 py-1.5"
          >
            <summary className="cursor-pointer text-sm font-medium">
              {t("backupStores.s3Advanced")}
            </summary>
            <div className="mt-3 flex flex-col gap-4">
              {text("store-region", "region", t("backupStores.region"), {
                hint: t("help.backupStores.region"),
              })}
              {text("store-prefix", "prefix", t("backupStores.prefix"), {
                hint: t("backupStores.prefixHint"),
              })}
              <div className="flex items-center gap-2">
                <Checkbox
                  id="store-path-style"
                  checked={form.pathStyle}
                  onCheckedChange={(on) => onChange({ pathStyle: on === true })}
                />
                <Label htmlFor="store-path-style">{t("backupStores.pathStyle")}</Label>
              </div>
              <Field
                id="store-ca"
                label={t("backupStores.caPem")}
                error={errors.caPem}
                help={t("backupStores.caHint")}
              >
                {(a11y) => (
                  <textarea
                    id="store-ca"
                    rows={3}
                    spellCheck={false}
                    autoComplete="off"
                    value={form.caPem}
                    onChange={(e) => onChange({ caPem: e.target.value })}
                    className={TEXTAREA}
                    {...a11y}
                  />
                )}
              </Field>
            </div>
          </details>
        </>
      )}
      <div className="flex flex-col gap-1.5">
        <div className="flex items-center gap-2">
          <Checkbox
            id="store-read-only"
            checked={form.readOnly}
            aria-describedby="store-read-only-hint"
            onCheckedChange={(on) =>
              onChange({
                readOnly: on === true,
                // 읽기 전용은 있는 저장소를 연다 — 새 키를 만들지 않는다.
                ...(on === true && form.encryption === "generate" && { encryption: "none" }),
              })
            }
          />
          <Label htmlFor="store-read-only">{t("backupStores.readOnly")}</Label>
        </div>
        <p id="store-read-only-hint" className="text-xs text-muted-foreground">
          {t("backupStores.readOnlyHint")}
        </p>
      </div>
      {form.readOnly &&
        form.backend === "pool" &&
        text("store-id", "storeId", t("backupStores.storeId"), {
          hint: t("backupStores.storeIdHint"),
        })}
    </>
  );
}

/** ② 암호화 */
function EncryptionStep({ form, errors, onChange }: StepProps) {
  const { t } = useTranslation();
  const choices: EncryptionChoice[] = form.readOnly
    ? ["none", "recovery", "escrow"]
    : ["none", "generate", "recovery", "escrow"];
  const wraps =
    !form.readOnly && (form.encryption === "generate" || form.encryption === "recovery");
  return (
    <>
      <fieldset className="flex flex-col gap-2">
        {/* 구획 제목(ⓘ 포함)이 이름을 보인다 — 묶음 이름은 읽어 주기에만 */}
        <legend className="sr-only">{t("backupStores.encryption")}</legend>
        {choices.map((choice) => (
          <label key={choice} className="flex items-start gap-2 text-sm">
            <input
              type="radio"
              name="store-encryption"
              value={choice}
              checked={form.encryption === choice}
              onChange={() => onChange({ encryption: choice })}
              className="mt-1"
            />
            <span className="flex flex-col">
              <span className="font-medium">{t(`backupStores.encrypt.${choice}`)}</span>
              <span className="text-xs text-muted-foreground">
                {t(`backupStores.encryptHint.${choice}`)}
              </span>
            </span>
          </label>
        ))}
      </fieldset>
      {form.encryption === "recovery" && (
        <Field
          id="store-recovery-key"
          label={t("backupStores.key.recoveryKey")}
          error={errors.recoveryKey}
          help={t("backupStores.recoveryKeyHint")}
        >
          {(a11y) => (
            <Input
              id="store-recovery-key"
              autoComplete="off"
              spellCheck={false}
              placeholder="OPK1-…"
              className="font-mono"
              value={form.recoveryKey}
              onChange={(e) => onChange({ recoveryKey: e.target.value })}
              {...a11y}
            />
          )}
        </Field>
      )}
      {form.encryption === "escrow" && (
        <Field
          id="store-unlock"
          label={t("backupStores.unlockPassphrase")}
          error={errors.unlockPassphrase}
          help={t("backupStores.unlockHint")}
        >
          {(a11y) => (
            <Input
              id="store-unlock"
              type="password"
              autoComplete="new-password"
              value={form.unlockPassphrase}
              onChange={(e) => onChange({ unlockPassphrase: e.target.value })}
              {...a11y}
            />
          )}
        </Field>
      )}
      {wraps && (
        <Field
          id="store-escrow"
          label={t("backupStores.escrowPassphrase")}
          error={errors.escrowPassphrase}
          help={t("backupStores.escrowHint")}
        >
          {(a11y) => (
            <Input
              id="store-escrow"
              type="password"
              autoComplete="new-password"
              value={form.escrowPassphrase}
              onChange={(e) => onChange({ escrowPassphrase: e.target.value })}
              {...a11y}
            />
          )}
        </Field>
      )}
    </>
  );
}

/** ③ GC·검증 일정(UTC) */
function ScheduleStep({ form, errors, onChange }: StepProps) {
  const { t } = useTranslation();
  return (
    <>
      <Field
        id="store-gc-at"
        label={t("backupStores.gcAt")}
        error={errors.gcAt}
        help={t("help.backupStores.gcAt")}
        info="backupStores.gc"
      >
        {(a11y) => (
          <Input
            id="store-gc-at"
            placeholder="05:00"
            value={form.gcAt}
            onChange={(e) => onChange({ gcAt: e.target.value })}
            {...a11y}
          />
        )}
      </Field>
      <DaysField
        id="store-gc-day"
        legend={t("backupStores.gcDays")}
        days={form.gcDays}
        onChange={(gcDays) => onChange({ gcDays })}
      />
      <VerifyFields id="store-verify" form={form} errors={errors} onChange={onChange} />
    </>
  );
}
