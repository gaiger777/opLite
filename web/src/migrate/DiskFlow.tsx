import { useQueryClient } from "@tanstack/react-query";
import { Upload } from "lucide-react";
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import type { components } from "@/api/schema";
import { Field } from "@/components/Field";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { formatBytes } from "@/lib/format";
import type { FlowProps } from "@/migrate/flow";
import { MIGRATED_FROM_LABEL } from "@/migrate/sources";
import { StepForm } from "@/migrate/WizardSteps";
import { nameFromFile } from "@/storage/upload";
import { UploadDialog } from "@/storage/UploadDialog";
import { defaultMachine, emptyForm, toSpec, validate, type VmFormValues } from "@/vms/form";

type Schemas = components["schemas"];

/** 디스크 이미지 원본의 단계(원본 표 `disk`: 원본 · 파일 올리기 · VM 사양 · 확인) */
type Step = "upload" | "spec" | "confirm";
const INDEX: Record<Step, number> = { upload: 1, spec: 2, confirm: 3 };

/** VM 사양 입력(글 그대로) */
interface Spec {
  name: string;
  cores: string;
  memory: string;
  network: string;
  firmware: Schemas["Firmware"];
  bus: Schemas["DiskBus"];
  start: boolean;
}

/**
 * 디스크 이미지(qcow2·vmdk·raw) 원본: ① 이미지를 볼륨으로 올리거나(`/uploads`·`/volumes/import` — 스토리지의 올리기 대화상자
 * 그대로) 이미 올린 볼륨을 고르고 ② VM 사양(기본값을 채움) ③ 확인하면 그 볼륨을 첫 디스크로 붙인 VM을 만든다(`POST /vms`).
 * 서버에 새 API는 없다 — 볼륨 가져오기 뒤 VM 만들기를 웹이 잇는다.
 */
export function DiskFlow({ onBack, onStep }: FlowProps) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  const volumes = useList("volume");
  const networks = useList("network");
  const nodes = useList("node");
  const vms = useList("vm");
  const [step, setStep] = useState<Step>("upload");
  const [uploading, setUploading] = useState(false);
  const [volume, setVolume] = useState("");
  const [spec, setSpec] = useState<Spec>({
    name: "",
    cores: "2",
    memory: "2048",
    network: "user",
    firmware: "bios",
    bus: "virtio-blk",
    start: true,
  });
  const [errors, setErrors] = useState<Record<string, string>>({});
  useEffect(() => onStep(INDEX[step]), [step, onStep]);
  const set = (patch: Partial<Spec>) => setSpec((s) => ({ ...s, ...patch }));

  // 붙지 않은 디스크 볼륨(ISO·다른 VM의 디스크는 뺀다). 가져오는 중인 볼륨은 보이되 고를 수 없다.
  const disks = (volumes.data ?? [])
    .filter((v) => (v.spec.content ?? "disk") === "disk" && !v.status.attached_to)
    .sort((a, b) => a.name.localeCompare(b.name));
  const chosen = disks.find((v) => v.name === volume);

  function values(): VmFormValues {
    const base = emptyForm(defaultMachine(nodes.data ?? []));
    return {
      ...base,
      name: spec.name,
      cores: spec.cores,
      memory: spec.memory,
      firmware: spec.firmware,
      disks: [{ kind: "existing", volume, pool: "", sizeGib: "", bus: spec.bus, bootOrder: "1" }],
      nics: [{ ...base.nics[0]!, network: spec.network }],
      start: spec.start,
    };
  }

  async function submit() {
    if (step === "upload") {
      if (!chosen || chosen.status.phase !== "ready") {
        setErrors({ volume: "migrations.disk.errors.volume" });
        return false;
      }
      setErrors({});
      if (spec.name === "") {
        set({ name: nameFromFile(volume) });
      }
      setStep("spec");
      return false;
    }
    if (step === "spec") {
      const found = validate(values(), true);
      if (vms.data?.some((vm) => vm.name === spec.name)) {
        found.name = "migrations.disk.errors.vmExists";
      }
      setErrors(found);
      if (Object.keys(found).length === 0) {
        setStep("confirm");
      }
      return false;
    }
    const v = values();
    const vm = await call(
      api.POST("/vms", {
        body: {
          name: v.name,
          labels: { [MIGRATED_FROM_LABEL]: "disk" },
          spec: toSpec(v, v.start ? "running" : "stopped"),
        },
      }),
    );
    await queryClient.invalidateQueries({ queryKey: ["vm"] });
    toast.success(t("migrations.disk.created", { name: vm.name }));
    void navigate(`/vms/${encodeURIComponent(vm.name)}`);
  }

  function back() {
    setErrors({});
    if (step === "upload") {
      onBack();
    } else {
      setStep(step === "confirm" ? "spec" : "upload");
    }
  }

  const fieldError = (key: string) => (errors[key] ? errors[key] : undefined);

  return (
    <>
      <StepForm
        title={t(`migrations.disk.${step}.title`)}
        description={t(`migrations.disk.${step}.description`)}
        submitLabel={
          step === "confirm"
            ? t("migrations.disk.create")
            : t("migrations.wizard.nextTo", {
                step: t(`migrations.step.${step === "upload" ? "spec" : "confirm"}`),
              })
        }
        onBack={back}
        onClose={() => {}}
        onSubmit={submit}
      >
        {step === "upload" && (
          <>
            <div className="flex flex-wrap items-center gap-2">
              <Button type="button" variant="outline" onClick={() => setUploading(true)}>
                <Upload />
                {t("migrations.disk.uploadButton")}
              </Button>
              <span className="text-xs text-muted-foreground">{t("migrations.disk.formats")}</span>
            </div>
            <Field
              id="disk-volume"
              label={t("migrations.disk.volume")}
              error={fieldError("volume")}
              help={t("migrations.disk.volumeHint")}
            >
              {(a11y) => (
                <NativeSelect
                  id="disk-volume"
                  className="w-full"
                  value={volume}
                  onChange={(e) => setVolume(e.target.value)}
                  {...a11y}
                >
                  <NativeSelectOption value="">{t("migrations.disk.pick")}</NativeSelectOption>
                  {disks.map((v) => (
                    <NativeSelectOption
                      key={v.id}
                      value={v.name}
                      disabled={v.status.phase !== "ready"}
                    >
                      {v.status.phase === "ready"
                        ? t("migrations.disk.volumeOption", {
                            name: v.name,
                            pool: v.spec.pool,
                            size: formatBytes(v.spec.size_bytes),
                          })
                        : t("migrations.disk.importing", { name: v.name })}
                    </NativeSelectOption>
                  ))}
                </NativeSelect>
              )}
            </Field>
          </>
        )}
        {step === "spec" && (
          <div className="grid gap-4 sm:grid-cols-2">
            <Field id="disk-vm-name" label={t("common.name")} error={fieldError("name")}>
              {(a11y) => (
                <Input
                  id="disk-vm-name"
                  value={spec.name}
                  onChange={(e) => set({ name: e.target.value })}
                  {...a11y}
                />
              )}
            </Field>
            <Field
              id="disk-vm-cores"
              label={t("migrations.disk.vcpus")}
              error={fieldError("cores")}
            >
              {(a11y) => (
                <Input
                  id="disk-vm-cores"
                  inputMode="numeric"
                  value={spec.cores}
                  onChange={(e) => set({ cores: e.target.value })}
                  {...a11y}
                />
              )}
            </Field>
            <Field
              id="disk-vm-memory"
              label={t("migrations.disk.memory")}
              error={fieldError("memory")}
            >
              {(a11y) => (
                <Input
                  id="disk-vm-memory"
                  inputMode="numeric"
                  value={spec.memory}
                  onChange={(e) => set({ memory: e.target.value })}
                  {...a11y}
                />
              )}
            </Field>
            <Field id="disk-vm-network" label={t("migrations.disk.network")}>
              {(a11y) => (
                <NativeSelect
                  id="disk-vm-network"
                  className="w-full"
                  value={spec.network}
                  onChange={(e) => set({ network: e.target.value })}
                  {...a11y}
                >
                  <NativeSelectOption value="user">
                    {t("migrations.disk.userNetwork")}
                  </NativeSelectOption>
                  {(networks.data ?? []).map((n) => (
                    <NativeSelectOption key={n.id} value={n.name}>
                      {n.name}
                    </NativeSelectOption>
                  ))}
                </NativeSelect>
              )}
            </Field>
            <Field
              id="disk-vm-firmware"
              label={t("migrations.disk.firmware")}
              help={t("migrations.disk.firmwareHint")}
            >
              {(a11y) => (
                <NativeSelect
                  id="disk-vm-firmware"
                  className="w-full"
                  value={spec.firmware}
                  onChange={(e) => set({ firmware: e.target.value as Spec["firmware"] })}
                  {...a11y}
                >
                  <NativeSelectOption value="bios">BIOS</NativeSelectOption>
                  <NativeSelectOption value="uefi">UEFI</NativeSelectOption>
                </NativeSelect>
              )}
            </Field>
            <Field
              id="disk-vm-bus"
              label={t("migrations.disk.bus")}
              help={t("migrations.disk.busHint")}
            >
              {(a11y) => (
                <NativeSelect
                  id="disk-vm-bus"
                  className="w-full"
                  value={spec.bus}
                  onChange={(e) => set({ bus: e.target.value as Spec["bus"] })}
                  {...a11y}
                >
                  <NativeSelectOption value="virtio-blk">virtio-blk</NativeSelectOption>
                  <NativeSelectOption value="sata">SATA</NativeSelectOption>
                </NativeSelect>
              )}
            </Field>
            {Object.keys(errors).some((k) => !["name", "cores", "memory"].includes(k)) && (
              <p role="alert" className="text-sm text-destructive sm:col-span-2">
                {Object.entries(errors)
                  .filter(([k]) => !["name", "cores", "memory"].includes(k))
                  .map(([, key]) => t(key))
                  .join(" ")}
              </p>
            )}
          </div>
        )}
        {step === "confirm" && (
          <>
            <dl className="grid grid-cols-[max-content_1fr] gap-x-6 gap-y-1.5 text-sm">
              <dt className="text-muted-foreground">{t("common.name")}</dt>
              <dd>{spec.name}</dd>
              <dt className="text-muted-foreground">{t("migrations.disk.volume")}</dt>
              <dd className="break-all">{volume}</dd>
              <dt className="text-muted-foreground">{t("migrations.disk.vcpus")}</dt>
              <dd className="tabular-nums">{spec.cores}</dd>
              <dt className="text-muted-foreground">{t("migrations.disk.memory")}</dt>
              <dd className="tabular-nums">{spec.memory}</dd>
              <dt className="text-muted-foreground">{t("migrations.disk.network")}</dt>
              <dd>{spec.network === "user" ? t("migrations.disk.userNetwork") : spec.network}</dd>
              <dt className="text-muted-foreground">{t("migrations.disk.firmware")}</dt>
              <dd>{spec.firmware.toUpperCase()}</dd>
              <dt className="text-muted-foreground">{t("migrations.disk.bus")}</dt>
              <dd>{spec.bus}</dd>
            </dl>
            <label className="flex items-center gap-2 text-sm">
              <input
                type="checkbox"
                checked={spec.start}
                onChange={(e) => set({ start: e.target.checked })}
              />
              {t("migrations.disk.start")}
            </label>
          </>
        )}
      </StepForm>
      {uploading && <UploadDialog onClose={() => setUploading(false)} />}
    </>
  );
}
