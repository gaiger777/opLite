import { useQueryClient } from "@tanstack/react-query";
import { type RefObject, useState } from "react";
import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router";

import { call, useApi } from "@/api/client";
import { useList } from "@/api/live";
import type { Backup } from "@/api/types";
import {
  type CheckWait,
  type CreateRecoveryCheck,
  checkHref,
  DEFAULT_TIMEOUT_SECS,
  MAX_TIMEOUT_SECS,
  MIN_TIMEOUT_SECS,
  refreshChecks,
  sourceNetworks,
} from "@/backups/recovery/points";
import { Field } from "@/components/Field";
import { CreateSheet } from "@/components/CreateSheet";
import { ListPending } from "@/components/ListPending";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { Switch } from "@/components/ui/switch";

const WAITS: readonly CheckWait[] = ["running", "agent", "ip", "app"];

/**
 * 복구 시험(부팅 검증·격리 복원) 만들기(계획 108 §7): 후보(차례대로)·디스크 풀·노드·기다릴 것·기다림 한도·격리 네트워크 맵
 * (백업 NIC의 네트워크마다 "거품(자동)" 또는 고른 네트워크)·keep. 고친 칸만 보낸다(나머지는 서버 기본값). 만들면 복구 시험 탭의
 * 그 시험 서랍으로 간다.
 */
export function CheckDialog({
  backups,
  keep: keepFirst = false,
  returnFocus,
  onClose,
}: {
  /** 후보 백업(같은 VM, 차례대로) */
  backups: readonly Backup[];
  /** 통과한 VM을 남기기(격리 복원)로 시작 */
  keep?: boolean;
  returnFocus?: RefObject<HTMLElement | null>;
  onClose(): void;
}) {
  const api = useApi();
  const { t } = useTranslation();
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  const pools = useList("storage-pool");
  const nodes = useList("node");
  const networks = useList("network");
  const [pool, setPool] = useState("");
  const [node, setNode] = useState("");
  const [wait, setWait] = useState<CheckWait | "">("");
  const [minutes, setMinutes] = useState(String(DEFAULT_TIMEOUT_SECS / 60));
  const [keep, setKeep] = useState(keepFirst);
  // 원본 네트워크 → 고른 격리 네트워크(없으면 거품)
  const [targets, setTargets] = useState<Record<string, string>>({});
  const [errors, setErrors] = useState<Record<string, string>>({});
  const sources = sourceNetworks(backups);

  async function submit() {
    const found: Record<string, string> = {};
    if (pool === "") {
      found.pool = "backups.errors.pool";
    }
    const secs = Number(minutes.trim()) * 60;
    if (!Number.isInteger(secs) || secs < MIN_TIMEOUT_SECS || secs > MAX_TIMEOUT_SECS) {
      found.timeout = "recoveryChecks.check.timeoutError";
    }
    setErrors(found);
    if (Object.keys(found).length > 0) {
      return false;
    }
    const map = Object.fromEntries(Object.entries(targets).filter(([, to]) => to !== ""));
    const body: CreateRecoveryCheck = {
      backups: backups.map((b) => b.id),
      pool,
      ...(node !== "" && { node }),
      ...(wait !== "" && { wait }),
      ...(secs !== DEFAULT_TIMEOUT_SECS && { timeout_secs: secs }),
      ...(Object.keys(map).length > 0 && { networks: map }),
      ...(keep && { keep: true }),
    };
    const check = await call(api.POST("/recovery-checks", { body }));
    void refreshChecks(queryClient);
    void navigate(checkHref(check.id));
  }

  return (
    <CreateSheet
      title={t(keep ? "recoveryChecks.check.titleKeep" : "recoveryChecks.check.title")}
      description={t(
        keep ? "recoveryChecks.check.descriptionKeep" : "recoveryChecks.check.description",
      )}
      submitLabel={t("recoveryChecks.check.submit")}
      size="lg"
      returnFocus={returnFocus}
      onClose={onClose}
      onSubmit={submit}
    >
      <div className="flex flex-col gap-1 text-sm">
        <p className="font-medium">{t("recoveryChecks.check.candidates")}</p>
        <ol className="list-decimal pl-5">
          {backups.map((b) => (
            <li key={b.id}>{b.name}</li>
          ))}
        </ol>
      </div>
      {!pools.isSuccess && <ListPending error={pools.error} />}
      <Field
        id="check-pool"
        label={t("backups.diskPool")}
        error={errors.pool}
        help={t("help.backups.restorePool")}
      >
        {(a11y) => (
          <NativeSelect
            id="check-pool"
            className="w-full"
            value={pool}
            onChange={(e) => setPool(e.target.value)}
            {...a11y}
          >
            <NativeSelectOption value="">{t("backups.choosePool")}</NativeSelectOption>
            {(pools.data ?? []).map((p) => (
              <NativeSelectOption key={p.id} value={p.name}>
                {p.name}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        )}
      </Field>
      <Field id="check-node" label={t("recoveryChecks.check.node")}>
        {(a11y) => (
          <NativeSelect
            id="check-node"
            className="w-full"
            value={node}
            onChange={(e) => setNode(e.target.value)}
            {...a11y}
          >
            <NativeSelectOption value="">{t("recoveryChecks.check.anyNode")}</NativeSelectOption>
            {(nodes.data ?? []).map((n) => (
              <NativeSelectOption key={n.id} value={n.name}>
                {n.name}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        )}
      </Field>
      <Field
        id="check-wait"
        label={t("recoveryChecks.check.wait")}
        help={t("recoveryChecks.check.waitHelp")}
      >
        {(a11y) => (
          <NativeSelect
            id="check-wait"
            className="w-full"
            value={wait}
            onChange={(e) => setWait(e.target.value as CheckWait | "")}
            {...a11y}
          >
            <NativeSelectOption value="">
              {t("recoveryChecks.check.waitDefault")}
            </NativeSelectOption>
            {WAITS.map((w) => (
              <NativeSelectOption key={w} value={w}>
                {t(`recoveryChecks.check.waitKind.${w}`)}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        )}
      </Field>
      <Field
        id="check-timeout"
        label={t("recoveryChecks.check.timeout")}
        error={errors.timeout}
        help={t("recoveryChecks.check.timeoutHelp")}
      >
        {(a11y) => (
          <Input
            id="check-timeout"
            inputMode="numeric"
            value={minutes}
            onChange={(e) => setMinutes(e.target.value)}
            {...a11y}
          />
        )}
      </Field>
      {sources.length > 0 && (
        <fieldset className="flex flex-col gap-2">
          <legend className="text-sm font-medium">{t("recoveryChecks.check.networks")}</legend>
          <p className="text-xs text-muted-foreground">{t("recoveryChecks.check.networksHint")}</p>
          {!networks.isSuccess && <ListPending error={networks.error} />}
          {sources.map((from, i) => (
            <Field
              key={from}
              id={`check-net-${i}`}
              label={t("recoveryChecks.check.networkFor", { name: from })}
              help={t("recoveryChecks.check.networkHelp")}
            >
              {(a11y) => (
                <NativeSelect
                  id={`check-net-${i}`}
                  className="w-full"
                  value={targets[from] ?? ""}
                  onChange={(e) => setTargets({ ...targets, [from]: e.target.value })}
                  {...a11y}
                >
                  <NativeSelectOption value="">
                    {t("recoveryChecks.check.bubble")}
                  </NativeSelectOption>
                  {(networks.data ?? [])
                    .filter((n) => n.name !== from)
                    .map((n) => (
                      <NativeSelectOption key={n.id} value={n.name}>
                        {n.name}
                      </NativeSelectOption>
                    ))}
                </NativeSelect>
              )}
            </Field>
          ))}
        </fieldset>
      )}
      <div className="flex flex-col gap-1.5">
        <div className="flex items-center gap-2">
          <Switch
            id="check-keep"
            checked={keep}
            aria-describedby="check-keep-hint"
            onCheckedChange={setKeep}
          />
          <Label htmlFor="check-keep">{t("recoveryChecks.check.keep")}</Label>
        </div>
        <p id="check-keep-hint" className="text-xs text-muted-foreground">
          {t("recoveryChecks.check.keepHint")}
        </p>
      </div>
    </CreateSheet>
  );
}
