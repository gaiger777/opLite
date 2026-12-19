// 여러 대 만들기 대화상자(계획 124): 이름 틀·첫 번호·자릿수, LAN NIC마다 DHCP | 고정 IP 범위(IP 지도에서 고름), 노드에 나누기,
// 서버 미리 보기 표(대마다 이름·주소·놓일 노드·문제 — `POST /vm-batch-checks`). 문제가 없으면 만들기(`POST /vm-batches` — Task 하나)
// 뒤 진행을 보이고, 끝나면 VM 목록으로 간다. 일부가 실패하면 빠진 대만 다시 만든다.
import { useEffect, useMemo, useState } from "react";
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router";

import { call, useApi } from "@/api/client";
import { useList } from "@/api/live";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import i18n from "@/i18n";
import { errorMessage } from "@/i18n/errors";
import { formatBytes, formatMib } from "@/lib/format";
import { cidrOf } from "@/sdn/ipMap";
import { IpMapButton } from "@/sdn/IpMapPicker";
import { trackTask } from "@/tasks/tasks";
import { useBuilder } from "@/vmBuilder/context";
import {
  type BatchOptions,
  batchBody,
  checkBatchBody,
  defaultPad,
  defaultPattern,
  expandNames,
  lanNics,
  missingNames,
  type StaticForm,
  type VmBatchCheck,
} from "@/vmBuilder/model/batch";

/** 번역한 묶음 문제 코드(그 밖은 서버 글 그대로) */
const BATCH_CODES = ["ip_exhausted", "spread_rule_skipped", "quota_exceeded"];

/** 표 칸에 짧게 번역해 보이는 대마다 문제 코드(그 밖은 서버 글 그대로) */
const ROW_CODES = [
  "no_node",
  "placement_rule",
  "insufficient_gpu",
  "no_capacity",
  "ha_capacity",
  "node_unavailable",
  "name_taken",
  "ip_in_use",
  "mac_in_use",
  "pool_space",
  "quota_exceeded",
  "overcommit",
];

/** 서버가 단 값(`params`)을 문구에 넣을 모양으로: `*_mib`는 사람 단위로(`need_mib` → `need`), 할당량은 차원 이름과 단위로 */
function shown(t: TFunction, params: Record<string, string>): Record<string, string> {
  const out: Record<string, string> = { ...params };
  for (const [key, value] of Object.entries(params)) {
    if (key.endsWith("_mib") && /^\d+$/.test(value)) {
      out[key.slice(0, -"_mib".length)] = formatMib(Number(value));
    }
  }
  const dim = params.dimension;
  if (dim) {
    out.dim = t(`folders.dim.${dim}`, { defaultValue: dim });
    const unit = dim.endsWith("_mib") ? formatMib : dim.endsWith("_bytes") ? formatBytes : String;
    for (const key of ["limit", "used"]) {
      if (/^\d+$/.test(params[key] ?? "")) {
        out[key] = unit(Number(params[key]));
      }
    }
  }
  return out;
}

/**
 * 문제 하나의 자세한 설명(표 칸에 마우스를 올리면): 서버가 값을 달았으면 그 값을 넣은 문구, 아니면 코드의 문구, 모르는
 * 코드면 서버 글 그대로
 */
function problemHelp(t: TFunction, p: VmBatchCheck["problems"][number]): string {
  const params = p.params ?? {};
  const base = "vmBuilder.batch";
  if (Object.keys(params).length > 0 && i18n.exists(`${base}.rowHelpWith.${p.code}`)) {
    return t(`${base}.rowHelpWith.${p.code}`, shown(t, params));
  }
  if (i18n.exists(`${base}.rowHelp.${p.code}`)) {
    return t(`${base}.rowHelp.${p.code}`);
  }
  return p.message;
}

const EMPTY_STATIC: StaticForm = { start: "", prefix: "24", gateway: "" };

export function BatchDialog({ count, onClose }: { count: number; onClose(): void }) {
  const { t } = useTranslation();
  const b = useBuilder();
  const api = useApi();
  const navigate = useNavigate();
  const [o, setO] = useState<BatchOptions>(() => ({
    count,
    pattern: defaultPattern(b.s.values.name),
    first: 1,
    pad: null,
    spread: true,
    statics: b.s.values.nics.map(() => null),
  }));
  const names = useMemo(() => expandNames(o), [o]);
  const body = useMemo(() => batchBody(b.s, b.ctx, o, names), [b.s, b.ctx, o, names]);
  const lan = lanNics(b.s, b.ctx);
  const [check, setCheck] = useState<VmBatchCheck | null>(null);
  const [checkError, setCheckError] = useState<string | null>(null);
  const [taskId, setTaskId] = useState<string | null>(null);
  const [sending, setSending] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const tasks = useList("task");
  const task = taskId ? tasks.data?.find((x) => x.id === taskId) : undefined;
  const state = task?.status.state;

  // 미리 보기: 고칠 때마다(잠깐 기다려) 서버 검사
  const text = body && names.length > 0 ? JSON.stringify(checkBatchBody(body)) : null;
  useEffect(() => {
    if (!text || taskId) {
      return;
    }
    let live = true;
    const id = setTimeout(() => {
      call(api.POST("/vm-batch-checks", { body: JSON.parse(text) }))
        .then((c) => {
          if (live) {
            setCheck(c);
            setCheckError(null);
          }
        })
        .catch((err: unknown) => {
          if (live) {
            setCheck(null);
            setCheckError(errorMessage(t, err));
          }
        });
    }, 400);
    return () => {
      live = false;
      clearTimeout(id);
    };
  }, [text, taskId, api, t]);

  useEffect(() => {
    if (state === "succeeded") {
      onClose();
      void navigate("/vms");
    }
  }, [state, onClose, navigate]);

  async function send(only?: string[]) {
    const req = only && body ? batchBody(b.s, b.ctx, o, only) : body;
    if (!req) {
      return;
    }
    setSending(true);
    setFailure(null);
    try {
      const made = await call(api.POST("/vm-batches", { body: req }));
      trackTask(made, t("tasks.op.vm-batch-create", { target: req.names[0] ?? "" }));
      setTaskId(made.id);
    } catch (err) {
      setFailure(errorMessage(t, err));
    } finally {
      setSending(false);
    }
  }

  const setStatic = (i: number, patch: Partial<StaticForm> | null) =>
    setO((x) => ({
      ...x,
      statics: x.statics.map((f, k) =>
        k === i ? patch && { ...(f ?? EMPTY_STATIC), ...patch } : f,
      ),
    }));
  const rows = check?.rows ?? [];
  const missing = state === "failed" ? missingNames(names, b.ctx) : [];
  const progress = task?.status.progress?.stage;
  // 첫 실패의 까닭은 서버가 단 코드(`reason_code`)로 짧게 번역하고, 모르는 코드면 서버 글 그대로
  const failedText = () => {
    const p = task?.status.failure?.params;
    return p?.reason_code && ROW_CODES.includes(p.reason_code)
      ? t("vmBuilder.batch.failedWhy", {
          names: p.failed ?? "",
          reason: t(`vmBuilder.batch.row.${p.reason_code}`),
        })
      : (task?.status.error ?? "");
  };
  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent size="xl" className="max-h-[90dvh] overflow-y-auto">
        <DialogTitle>{t("vmBuilder.batch.title", { count })}</DialogTitle>
        <DialogDescription>{t("vmBuilder.batch.text")}</DialogDescription>
        <fieldset className="grid grid-cols-3 gap-2" disabled={taskId !== null}>
          <div className="flex flex-col gap-1">
            <Label htmlFor="vb-batch-pattern">{t("vmBuilder.batch.pattern")}</Label>
            <Input
              id="vb-batch-pattern"
              value={o.pattern}
              onChange={(e) => setO({ ...o, pattern: e.target.value })}
            />
          </div>
          <div className="flex flex-col gap-1">
            <Label htmlFor="vb-batch-first">{t("vmBuilder.batch.first")}</Label>
            <Input
              id="vb-batch-first"
              type="number"
              min={0}
              value={o.first}
              onChange={(e) => setO({ ...o, first: Math.max(0, Number(e.target.value) || 0) })}
            />
          </div>
          <div className="flex flex-col gap-1">
            <Label htmlFor="vb-batch-pad">{t("vmBuilder.batch.pad")}</Label>
            <Input
              id="vb-batch-pad"
              type="number"
              min={0}
              max={6}
              value={o.pad ?? defaultPad(o.first, o.count)}
              onChange={(e) =>
                setO({ ...o, pad: Math.min(6, Math.max(0, Number(e.target.value) || 0)) })
              }
            />
          </div>
        </fieldset>
        {names.length === 0 && (
          <p className="text-sm text-destructive">{t("vmBuilder.batch.badPattern")}</p>
        )}
        {b.s.values.nics.map((n, i) =>
          lan[i] ? (
            <fieldset
              key={i}
              className="flex flex-wrap items-end gap-2 rounded-md border p-2"
              disabled={taskId !== null}
            >
              <legend className="px-1 text-xs text-muted-foreground">
                {t("vmBuilder.batch.nic", { n: i + 1, network: n.network })}
              </legend>
              <label className="flex items-center gap-1 text-sm">
                <input
                  type="radio"
                  name={`vb-batch-ip-${i}`}
                  checked={!o.statics[i]}
                  onChange={() => setStatic(i, null)}
                />
                {t("vmBuilder.batch.dhcp")}
              </label>
              <label className="flex items-center gap-1 text-sm">
                <input
                  type="radio"
                  name={`vb-batch-ip-${i}`}
                  checked={!!o.statics[i]}
                  onChange={() => setStatic(i, {})}
                />
                {t("vmBuilder.batch.static")}
              </label>
              {o.statics[i] && (
                <>
                  <Input
                    aria-label={t("vmBuilder.batch.start")}
                    placeholder="192.168.0.150"
                    className="w-40"
                    value={o.statics[i].start}
                    onChange={(e) => setStatic(i, { start: e.target.value })}
                  />
                  <span>/</span>
                  <Input
                    aria-label={t("vmBuilder.batch.prefix")}
                    className="w-16"
                    value={o.statics[i].prefix}
                    onChange={(e) => setStatic(i, { prefix: e.target.value })}
                  />
                  <Input
                    aria-label={t("vmBuilder.batch.gateway")}
                    placeholder={t("vmBuilder.batch.gateway")}
                    className="w-40"
                    value={o.statics[i].gateway}
                    onChange={(e) => setStatic(i, { gateway: e.target.value })}
                  />
                  <IpMapButton
                    needsRange
                    network={n.network}
                    cidr={cidrOf(
                      o.statics[i].start || o.statics[i].gateway,
                      Number(o.statics[i].prefix),
                    )}
                    gateway={o.statics[i].gateway || null}
                    value={o.statics[i].start || null}
                    count={names.length}
                    onPick={(ip) => setStatic(i, { start: ip })}
                  />
                  <p className="basis-full text-xs" data-level="warn">
                    {t("vmBuilder.batch.lanWarn")}
                  </p>
                </>
              )}
            </fieldset>
          ) : null,
        )}
        <div className="flex items-center gap-2">
          <Checkbox
            id="vb-batch-spread"
            checked={o.spread}
            disabled={taskId !== null}
            onCheckedChange={(c) => setO({ ...o, spread: c === true })}
          />
          <Label htmlFor="vb-batch-spread">{t("vmBuilder.batch.spread")}</Label>
        </div>
        <section aria-labelledby="vb-batch-preview" className="flex flex-col gap-1">
          <h2 id="vb-batch-preview" className="text-sm font-medium">
            {t("vmBuilder.batch.preview")}
          </h2>
          {checkError && <p className="text-sm text-destructive">{checkError}</p>}
          {(check?.problems ?? [])
            // LAN 고정 범위 경고는 그 칸 밑에 늘 보인다.
            .filter((p) => p.code !== "lan_unverified")
            .map((p, k) => (
              <p key={k} className="text-sm" data-level={p.level === "warn" ? "warn" : "error"}>
                {p.params &&
                Object.keys(p.params).length > 0 &&
                i18n.exists(`vmBuilder.batch.codeWith.${p.code}`)
                  ? t(`vmBuilder.batch.codeWith.${p.code}`, shown(t, p.params))
                  : BATCH_CODES.includes(p.code)
                    ? t(`vmBuilder.batch.code.${p.code}`, { message: p.message })
                    : p.message}
              </p>
            ))}
          <table className="w-full text-sm [&_td]:pr-3 [&_th]:pr-3 [&_th]:whitespace-nowrap">
            <thead className="text-left text-xs text-muted-foreground">
              <tr>
                <th>{t("common.name")}</th>
                <th>{t("vmBuilder.batch.ips")}</th>
                <th>{t("vmBuilder.batch.node")}</th>
                <th>{t("vmBuilder.batch.problems")}</th>
              </tr>
            </thead>
            <tbody>
              {rows.map((r) => (
                <tr key={r.name} className="border-t align-top" data-ok={r.ok}>
                  <td className="py-1 font-medium whitespace-nowrap">{r.name}</td>
                  <td className="whitespace-nowrap tabular-nums">
                    {r.ips
                      .map((ips, i) =>
                        ips.length ? ips.join(", ") : lan[i] ? t("vmBuilder.batch.dhcp") : "—",
                      )
                      .join(" · ")}
                  </td>
                  <td className="whitespace-nowrap">{r.node ?? r.start_node ?? "—"}</td>
                  <td
                    className={r.ok ? "text-muted-foreground" : "text-destructive"}
                    title={r.problems.map((p) => problemHelp(t, p)).join("\n") || undefined}
                  >
                    <span className="line-clamp-2">
                      {r.problems
                        .map((p) =>
                          ROW_CODES.includes(p.code)
                            ? t(`vmBuilder.batch.row.${p.code}`)
                            : p.message,
                        )
                        .join("; ") || "✓"}
                    </span>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
          {check?.spread_rule && (
            <p className="text-xs text-muted-foreground">
              {t("vmBuilder.batch.rule", { rule: check.spread_rule })}
            </p>
          )}
        </section>
        {taskId && (
          <p className="text-sm" aria-live="polite">
            {state === "failed"
              ? t("vmBuilder.batch.failed", { error: failedText() })
              : t("vmBuilder.batch.running", { stage: progress ?? "…" })}
          </p>
        )}
        {failure && (
          <p role="alert" className="text-sm text-destructive">
            {failure}
          </p>
        )}
        <DialogFooter>
          <Button type="button" variant="outline" onClick={onClose}>
            {t("vmBuilder.batch.close")}
          </Button>
          {state === "failed" && missing.length > 0 ? (
            <Button type="button" disabled={sending} onClick={() => void send(missing)}>
              {t("vmBuilder.batch.retry", { count: missing.length })}
            </Button>
          ) : (
            <Button
              type="button"
              disabled={sending || taskId !== null || !check?.ok}
              onClick={() => void send()}
            >
              {t("vmBuilder.batch.create", { count: names.length })}
            </Button>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
