// 계획 181: 풀 만들기의 "LUN 찾기" — 모든 노드가 배열에 붙어 본 LUN 표에서 있는 공유 볼륨 그룹을 고르거나 빈 LUN에 만든다. 노드
// 표에서 배열의 허용 목록에 넣을 이름을 복사하고 잠금을 준비한다. 비어 있지 않은 LUN에는 아무 단추도 없다(지우고 만들기는 없다).
import { useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { call, useApi } from "@/api/client";
import type { components } from "@/api/schema";
import { usePermissions } from "@/auth/usePermissions";
import { CopyButton } from "@/components/CopyButton";
import { Field } from "@/components/Field";
import { FormDialog } from "@/components/FormDialog";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { NativeSelect } from "@/components/ui/native-select";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { errorMessage } from "@/i18n/errors";
import { formatBytes } from "@/lib/format";
import { fcGaps, wwpnList } from "@/storage/fc";
import { lvmNameError } from "@/storage/pools";
import { trackTask, waitForTask } from "@/tasks/tasks";

type SanScan = components["schemas"]["SanScan"];
type Lun = SanScan["luns"][number];
type ScanNode = SanScan["nodes"][number];
export type SanScanRequest = components["schemas"]["SanScanRequest"];

export function SanLunFinder({
  vg,
  request,
  onChoose,
}: {
  /** 지금 고른 볼륨 그룹 */
  vg: string;
  /** 접속 칸을 검사해 보낼 본문을 만든다. 틀렸으면 없다(칸에 오류를 보인다). */
  request(): SanScanRequest | undefined;
  onChoose(vg: string): void;
}) {
  const api = useApi();
  const { t } = useTranslation();
  const admin = usePermissions().has("cluster.admin");
  const [scan, setScan] = useState<SanScan>();
  // 접속 없이 훑었으면(이미 보이는 LUN) 배열에 넣을 이름은 FC 포트의 WWPN이다(계획 189).
  const [direct, setDirect] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const [creating, setCreating] = useState<Lun>();
  const [preparing, setPreparing] = useState<ScanNode>();
  if (!admin) {
    return null;
  }

  async function run() {
    const body = request();
    if (!body) {
      return;
    }
    setBusy(true);
    setError(undefined);
    try {
      setScan(await call(api.POST("/san/scan", { body })));
      setDirect(!body.iscsi && !body.nvme);
    } catch (err) {
      setError(errorMessage(t, err));
    } finally {
      setBusy(false);
    }
  }

  const fc = direct && scan?.nodes.some((n) => (n.fc ?? []).length > 0);
  const gaps = fcGaps((fc && scan?.nodes) || []);
  return (
    <div className="flex min-w-0 flex-col gap-3">
      <div className="flex flex-col items-start gap-1.5">
        <Button type="button" variant="outline" disabled={busy} onClick={() => void run()}>
          {t(scan ? "san.scan.again" : "san.scan.button")}
        </Button>
        <p role="status" className="text-xs text-muted-foreground">
          {t(busy ? "san.scan.running" : "san.scan.hint")}
        </p>
        {error && (
          <p role="alert" className="text-sm text-destructive">
            {error}
          </p>
        )}
      </div>
      {scan && (
        <>
          {scan.luns.length === 0 ? (
            <p className="text-sm">{t("san.scan.none")}</p>
          ) : (
            <Table aria-label={t("san.scan.luns")}>
              <TableHeader>
                <TableRow>
                  <TableHead>{t("san.scan.lun")}</TableHead>
                  <TableHead>{t("san.scan.size")}</TableHead>
                  <TableHead>{t("san.scan.content")}</TableHead>
                  <TableHead>{t("san.scan.seen")}</TableHead>
                  <TableHead>
                    <span className="sr-only">{t("vms.actions")}</span>
                  </TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {scan.luns.map((lun) => (
                  <LunRow
                    key={lun.wwid}
                    lun={lun}
                    nodes={scan.nodes}
                    gaps={gaps}
                    vg={vg}
                    onChoose={onChoose}
                    onCreate={() => setCreating(lun)}
                  />
                ))}
              </TableBody>
            </Table>
          )}
          {fc && (
            <div className="flex items-center gap-2 text-sm">
              <CopyButton text={wwpnList(scan.nodes)} label={t("san.fc.copyAll")} />
              {t("san.fc.copyAll")}
            </div>
          )}
          <Table aria-label={t("san.scan.nodes")}>
            <TableHeader>
              <TableRow>
                <TableHead>{t("san.scan.node")}</TableHead>
                <TableHead>{t("san.scan.name")}</TableHead>
                <TableHead>{t("san.scan.locking")}</TableHead>
                <TableHead>
                  <span className="sr-only">{t("vms.actions")}</span>
                </TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {scan.nodes.map((n) => (
                <TableRow key={n.id}>
                  <TableCell>
                    {n.name}
                    {n.error && (
                      <p className="text-xs break-words whitespace-normal text-warning-fg">
                        {n.error}
                      </p>
                    )}
                  </TableCell>
                  <TableCell className="whitespace-normal">
                    {n.initiator && (
                      <span className="inline-flex items-center gap-1">
                        <span className="font-mono text-xs break-all">{n.initiator}</span>
                        <CopyButton
                          text={n.initiator}
                          label={t("san.scan.copy", { node: n.name })}
                        />
                      </span>
                    )}
                    {fc && n.fc?.length ? (
                      <NodeWwpns node={n} gap={gaps.get(n.id)} />
                    ) : (
                      !n.initiator && "—"
                    )}
                  </TableCell>
                  <TableCell>
                    {t(n.locking ? "san.scan.prepared" : "san.scan.notPrepared")}
                  </TableCell>
                  <TableCell>
                    {!n.locking && (
                      <Button
                        type="button"
                        variant="outline"
                        size="sm"
                        aria-label={t("san.scan.prepareNamed", { node: n.name })}
                        onClick={() => setPreparing(n)}
                      >
                        {t("san.scan.prepare")}
                      </Button>
                    )}
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </>
      )}
      {creating && scan && (
        <CreateVgDialog
          lun={creating}
          nodes={scan.nodes.filter((n) => n.locking && creating.nodes.includes(n.id))}
          onClose={() => setCreating(undefined)}
          onCreated={onChoose}
        />
      )}
      {preparing && (
        <FormDialog
          title={t("san.scan.prepareTitle", { node: preparing.name })}
          description={t("san.scan.prepareDescription")}
          submitLabel={t("san.scan.prepare")}
          onClose={() => setPreparing(undefined)}
          onSubmit={async () => {
            const task = await call(api.POST("/san/prepare", { body: { node: preparing.id } }));
            trackTask(task, t("tasks.op.san-prepare", { target: preparing.name }));
          }}
        >
          {null}
        </FormDialog>
      )}
    </div>
  );
}

/** 노드의 FC 포트마다 WWPN과 복사 단추, 끊긴 링크, 보이지 않는 배열 포트(조닝 확인) */
function NodeWwpns({
  node,
  gap,
}: {
  node: ScanNode;
  gap: { none: boolean; missing: string[] } | undefined;
}) {
  const { t } = useTranslation();
  return (
    <div className="flex flex-col gap-1">
      {(node.fc ?? []).map((p) => (
        <span key={p.wwpn} className="inline-flex flex-wrap items-center gap-1">
          <span className="font-mono text-xs">{p.wwpn}</span>
          <CopyButton text={p.wwpn} label={t("san.fc.copy", { node: node.name, wwpn: p.wwpn })} />
          {p.state !== "online" && (
            <span className="text-xs text-warning-fg">{t(`san.fc.state.${p.state}`)}</span>
          )}
        </span>
      ))}
      {gap && (gap.none || gap.missing.length > 0) && (
        <p className="text-xs break-words text-warning-fg">
          {gap.none
            ? t("san.fc.noTargets")
            : t("san.fc.zoning", { targets: gap.missing.join(", ") })}
        </p>
      )}
    </div>
  );
}

function LunRow({
  lun,
  nodes,
  gaps,
  vg,
  onChoose,
  onCreate,
}: {
  lun: Lun;
  nodes: readonly ScanNode[];
  gaps: ReturnType<typeof fcGaps>;
  vg: string;
  onChoose(vg: string): void;
  onCreate(): void;
}) {
  const { t } = useTranslation();
  const { content } = lun;
  const blind = nodes.filter((n) => !lun.nodes.includes(n.id));
  // 배열 포트는 다 보이는데 FC LUN만 없는 노드: 조닝이 아니라 배열의 호스트 매핑이다.
  const unmapped = blind.filter((n) => {
    const gap = gaps.get(n.id);
    return lun.fc && gap && !gap.none && gap.missing.length === 0;
  });
  return (
    <TableRow>
      <TableCell className="whitespace-normal">
        <span className="font-mono text-xs break-all">{lun.wwid}</span>
        {lun.product && <p className="text-xs text-muted-foreground">{lun.product}</p>}
      </TableCell>
      <TableCell className="whitespace-normal">
        {formatBytes(lun.size_bytes)}
        {(lun.growable_bytes ?? 0) > 0 && (
          <p className="text-xs text-muted-foreground">
            {t("san.grow.growable", { size: formatBytes(lun.growable_bytes!) })}
          </p>
        )}
      </TableCell>
      <TableCell className="whitespace-normal">
        {content.kind === "empty"
          ? t("san.scan.empty")
          : content.kind === "shared_vg"
            ? t("san.scan.sharedVg", { name: content.name })
            : content.what}
      </TableCell>
      <TableCell className="whitespace-normal">
        {t("san.scan.seenOf", { count: lun.nodes.length, total: nodes.length })}
        {blind.length > 0 && (
          <p className="text-xs text-warning-fg">
            {t("san.scan.notAll", { nodes: blind.map((n) => n.name).join(", ") })}
          </p>
        )}
        {unmapped.length > 0 && (
          <p className="text-xs text-warning-fg">
            {t("san.fc.masking", { nodes: unmapped.map((n) => n.name).join(", ") })}
          </p>
        )}
      </TableCell>
      <TableCell>
        {content.kind === "shared_vg" &&
          (content.name === vg ? (
            t("san.scan.chosen")
          ) : (
            <Button
              type="button"
              variant="outline"
              size="sm"
              aria-label={t("san.scan.useNamed", { name: content.name })}
              onClick={() => onChoose(content.name)}
            >
              {t("san.scan.use")}
            </Button>
          ))}
        {content.kind === "empty" && (
          <Button
            type="button"
            variant="outline"
            size="sm"
            aria-label={t("san.scan.createNamed", { lun: lun.wwid })}
            onClick={onCreate}
          >
            {t("san.scan.create")}
          </Button>
        )}
      </TableCell>
    </TableRow>
  );
}

/** 빈 LUN에 공유 볼륨 그룹 만들기. `nodes`는 잠금 준비가 되었고 LUN이 보이는 노드다. */
function CreateVgDialog({
  lun,
  nodes,
  onClose,
  onCreated,
}: {
  lun: Lun;
  nodes: readonly ScanNode[];
  onClose(): void;
  onCreated(vg: string): void;
}) {
  const api = useApi();
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const [name, setName] = useState("");
  const [node, setNode] = useState(nodes[0]?.id ?? "");
  const [error, setError] = useState<string>();

  async function submit() {
    const found = lvmNameError(name);
    setError(found);
    if (found) {
      return false;
    }
    const task = await call(
      api.POST("/san/volume-groups", { body: { node, wwid: lun.wwid, vg: name } }),
    );
    const target = nodes.find((n) => n.id === node)?.name ?? node;
    trackTask(task, t("tasks.op.san-volume-group-create", { target }));
    // 만들지 못한 이름으로 풀을 만들지 않게 끝난 뒤에 채운다. 실패하면 까닭이 이 창에 보인다.
    await waitForTask(queryClient, task.id);
    onCreated(name);
  }

  return (
    <FormDialog
      title={t("san.scan.createTitle")}
      description={t("san.scan.createDescription", {
        lun: lun.wwid,
        size: formatBytes(lun.size_bytes),
      })}
      submitLabel={t("san.scan.create")}
      submitDisabled={nodes.length === 0}
      onClose={onClose}
      onSubmit={submit}
    >
      {nodes.length === 0 ? (
        <p className="text-sm text-warning-fg">{t("san.scan.noPrepared")}</p>
      ) : (
        <>
          <Field id="vg-name" label={t("san.scan.vgName")} error={error}>
            {(a11y) => (
              <Input
                id="vg-name"
                placeholder="san"
                value={name}
                onChange={(e) => setName(e.target.value)}
                {...a11y}
              />
            )}
          </Field>
          <Field id="vg-node" label={t("san.scan.node")}>
            {(a11y) => (
              <NativeSelect
                id="vg-node"
                value={node}
                onChange={(e) => setNode(e.target.value)}
                {...a11y}
              >
                {nodes.map((n) => (
                  <option key={n.id} value={n.id}>
                    {n.name}
                  </option>
                ))}
              </NativeSelect>
            )}
          </Field>
        </>
      )}
    </FormDialog>
  );
}
