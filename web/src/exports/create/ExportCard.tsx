// VM 내보내기 빠른 카드(만들기 개편 CX-9, 설계 §10 줄 42): VM 메뉴의 "OVA로 내보내기…"가 내보내기 보기(`?export=<VM>`)를 열면
// 목록 위 제자리에 펼쳐진다. 이름 한 칸(비우면 서버가 `<VM>-<시각>`), 풀(파일 풀 가운데 여유가 가장 큰 것)·게스트 OS(VM의 OS 기록
// `status.guest_os`에서 VMware guestId 추측 — 모르면 서버 기본)·하드웨어 버전 14·MAC 그대로 끔은 "자동" 칩. Enter 한 번.
// 요청은 옛 서랍 그대로(`exportBody`).
import { useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, ApiError, call } from "@/api/client";
import { useList } from "@/api/live";
import type { Vm } from "@/api/types";
import { objectTarget } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { Field } from "@/components/Field";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { QuickCreate } from "@/composer/QuickCreate";
import { roomiestPool } from "@/composer/suggest";
import { archOf } from "@/cpu/cpu";
import { exportBody, filePools, refreshExports, validHwVersion } from "@/exports/exports";
import { codeMessage } from "@/i18n/errors";
import { trackTask } from "@/tasks/tasks";

interface ExportValues {
  /** 고른 풀(null — 자동) */
  pool: string | null;
  name: string;
  /** 고친 게스트 OS(null — VM의 OS에서 추측) */
  guestOs: string | null;
  hwVersion: string;
  keepMacs: boolean;
}

/**
 * 게스트 에이전트가 알린 OS 이름(`Ubuntu 24.04.1 LTS`)에서 VMware guestId(x86_64만 — aarch64 guestId는 추측하지 않는다).
 * 모르면 null(서버가 가져온 VM의 원본 값, 그것도 없으면 `otherGuest64`).
 */
export function guestIdFrom(os: string | null | undefined, arch: "x86_64" | "aarch64" | undefined) {
  if (!os || arch === "aarch64") {
    return null;
  }
  const s = os.toLowerCase();
  const major = (re: RegExp) => Number(re.exec(s)?.[1] ?? NaN);
  if (s.includes("ubuntu")) {
    return "ubuntu64Guest";
  }
  if (s.includes("debian")) {
    const n = major(/(\d+)/);
    return Number.isNaN(n) ? "debian10_64Guest" : `debian${Math.min(Math.max(n, 10), 12)}_64Guest`;
  }
  if (s.includes("rocky")) {
    return "rockylinux_64Guest";
  }
  if (s.includes("alma")) {
    return "almalinux_64Guest";
  }
  if (s.includes("centos")) {
    return major(/(\d+)/) >= 8 ? "centos8_64Guest" : "centos7_64Guest";
  }
  if (s.includes("red hat") || /\brhel\b/.test(s)) {
    const n = major(/(\d+)/);
    return Number.isNaN(n) ? "rhel9_64Guest" : `rhel${Math.min(Math.max(n, 7), 9)}_64Guest`;
  }
  if (s.includes("fedora")) {
    return "fedora64Guest";
  }
  if (s.includes("suse")) {
    return s.includes("opensuse") ? "opensuse64Guest" : "sles15_64Guest";
  }
  if (s.includes("windows")) {
    if (s.includes("2022") || s.includes("2025")) {
      return "windows2019srvNext_64Guest";
    }
    if (s.includes("2019")) {
      return "windows2019srv_64Guest";
    }
    if (s.includes("server")) {
      return "windows9Server64Guest";
    }
    return s.includes("11") ? "windows11_64Guest" : "windows9_64Guest";
  }
  if (s.includes("freebsd")) {
    const n = major(/(\d+)/);
    return Number.isNaN(n)
      ? "freebsd13_64Guest"
      : `freebsd${Math.min(Math.max(n, 11), 14)}_64Guest`;
  }
  if (s.includes("linux")) {
    return "otherLinux64Guest";
  }
  return null;
}

const FIELDS = "grid items-start gap-3 sm:grid-cols-2";

export function ExportCard({ vm, onClose }: { vm: Vm; onClose(): void }) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const queryClient = useQueryClient();
  const pools = useList("storage-pool");
  const nodes = useList("node");
  const choices = filePools(pools.data ?? []).filter((p) =>
    perms.has("storage.allocate", objectTarget("storage-pool", p)),
  );
  const best = roomiestPool(choices, nodes.data ?? []);
  const guessed = guestIdFrom(vm.status.guest_os, archOf(vm.spec.machine));
  const poolOf = (v: ExportValues) => v.pool ?? best?.value.name ?? "";
  const guestOf = (v: ExportValues) => v.guestOs ?? guessed ?? "";
  const title = t("vmExports.dialog.title", { name: vm.name });
  return (
    <QuickCreate<ExportValues>
      title={title}
      openLabel={title}
      submitLabel={t("vmExports.dialog.submit")}
      open
      onOpenChange={(o) => !o && onClose()}
      initial={() => ({ pool: null, name: "", guestOs: null, hwVersion: "14", keepMacs: false })}
      fields={(v, set) => (
        <div className={FIELDS}>
          <Field
            id="export-name"
            label={t("vmExports.dialog.name")}
            help={t("vmExports.dialog.nameHint")}
          >
            {(a11y) => (
              <Input
                id="export-name"
                autoComplete="off"
                placeholder={`${vm.name}-…`}
                value={v.name}
                onChange={(e) => set({ name: e.target.value })}
                {...a11y}
              />
            )}
          </Field>
        </div>
      )}
      chips={(v, set) => {
        const pool = poolOf(v);
        const guest = guestOf(v);
        return [
          {
            id: "pool",
            label: t("vmExports.dialog.pool"),
            value: pool || t("vmExports.dialog.noPool"),
            why: v.pool === null && best ? t(`composer.why.${best.why}`) : undefined,
            field: (
              <Field
                id="export-pool"
                label={t("vmExports.dialog.pool")}
                help={t("vmExports.dialog.poolHint")}
              >
                {(a11y) => (
                  <NativeSelect
                    id="export-pool"
                    className="w-full"
                    value={pool}
                    onChange={(e) => set({ pool: e.target.value })}
                    {...a11y}
                  >
                    {choices.length === 0 && (
                      <NativeSelectOption value="">
                        {t("vmExports.dialog.noPool")}
                      </NativeSelectOption>
                    )}
                    {choices.map((p) => (
                      <NativeSelectOption key={p.id} value={p.name}>
                        {p.name} ({p.spec.backend.kind})
                      </NativeSelectOption>
                    ))}
                  </NativeSelect>
                )}
              </Field>
            ),
          },
          {
            id: "guest",
            label: t("vmExports.dialog.guestOs"),
            value: guest || t("vmExports.create.serverDefault"),
            why:
              v.guestOs === null
                ? guessed
                  ? t("vmExports.create.guestWhy", { os: vm.status.guest_os })
                  : t("vmExports.create.guestUnknown")
                : undefined,
            field: (
              <Field
                id="export-guest-os"
                label={t("vmExports.dialog.guestOs")}
                help={t("vmExports.dialog.guestOsHint")}
              >
                {(a11y) => (
                  <Input
                    id="export-guest-os"
                    autoComplete="off"
                    value={guest}
                    placeholder="ubuntu64Guest"
                    onChange={(e) => set({ guestOs: e.target.value })}
                    {...a11y}
                  />
                )}
              </Field>
            ),
          },
          {
            id: "hw",
            label: t("vmExports.dialog.hwVersion"),
            value: v.hwVersion || "14",
            why: v.hwVersion === "14" ? t("vmExports.create.hwWhy") : undefined,
            field: (
              <Field
                id="export-hw-version"
                label={t("vmExports.dialog.hwVersion")}
                help={t("vmExports.dialog.hwVersionHint")}
                info="vmExports.hwVersion"
              >
                {(a11y) => (
                  <Input
                    id="export-hw-version"
                    inputMode="numeric"
                    value={v.hwVersion}
                    onChange={(e) => set({ hwVersion: e.target.value })}
                    {...a11y}
                  />
                )}
              </Field>
            ),
          },
          {
            id: "macs",
            label: t("vmExports.dialog.keepMacs"),
            value: v.keepMacs ? t("vmExports.create.on") : t("vmExports.create.off"),
            field: (
              <div className="flex items-start gap-2">
                <Checkbox
                  id="export-keep-macs"
                  checked={v.keepMacs}
                  onCheckedChange={(c) => set({ keepMacs: c === true })}
                  aria-describedby="export-keep-macs-hint"
                />
                <div className="flex flex-col gap-0.5">
                  <Label htmlFor="export-keep-macs">{t("vmExports.dialog.keepMacs")}</Label>
                  <p id="export-keep-macs-hint" className="text-xs text-muted-foreground">
                    {t("vmExports.dialog.keepMacsHint")}
                  </p>
                </div>
              </div>
            ),
          },
        ];
      }}
      problem={(v) =>
        !poolOf(v)
          ? t("vmExports.dialog.errors.pool")
          : !validHwVersion(v.hwVersion)
            ? t("vmExports.dialog.errors.hwVersion")
            : null
      }
      onCreate={async (v) => {
        let started;
        try {
          started = await call(
            api.POST("/vms/{key}/export", {
              params: { path: { key: vm.id } },
              body: exportBody({
                pool: poolOf(v),
                name: v.name,
                guestOs: guestOf(v),
                hwVersion: v.hwVersion,
                keepMacs: v.keepMacs,
              }),
            }),
          );
        } catch (err) {
          throw err instanceof ApiError
            ? new Error(codeMessage(t, err.code, err.message, "vmExports.errors"), { cause: err })
            : err;
        }
        trackTask(started.task, t("tasks.op.vm-export", { target: vm.name }));
        await refreshExports(queryClient);
        toast.success(t("vmExports.dialog.started", { name: started.export.name }));
        onClose();
      }}
    />
  );
}
