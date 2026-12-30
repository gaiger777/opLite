// 만들기 화면의 첫 칸(계획 175): VM인지 컨테이너인지. 노드의 커널을 함께 쓰는 컨테이너에는 따로 권한(`vm.container`)이 든다.
import { useTranslation } from "react-i18next";
import { useNavigate, useSearchParams } from "react-router";

import { useList } from "@/api/live";
import { usePermissions } from "@/auth/usePermissions";
import { InfoButton } from "@/components/InfoButton";
import { clusterHas } from "@/storage/san";

/** 컨테이너를 아는 노드의 기능(`orbivisor_types::node::CONTAINERS`) */
const CONTAINERS = "containers";
/** 강한 격리를 아는 노드의 기능(`orbivisor_types::node::CONTAINER_VM`). 이 컨테이너에는 `vm.container`가 들지 않는다. */
export const CONTAINER_VM = "container-vm";

export function KindSwitch({ kind }: { kind: "vm" | "container" }) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const [params] = useSearchParams();
  const perms = usePermissions();
  const nodes = useList("node");
  // 노드를 읽지 못하는 사용자에게는 서버가 알린다.
  const strong = !nodes.data || clusterHas(nodes.data, CONTAINER_VM);
  const reason =
    !strong && !perms.anywhere("vm.container")
      ? "needsPrivilege"
      : nodes.data && !clusterHas(nodes.data, CONTAINERS)
        ? "upgrading"
        : null;
  const go = (next: string) => {
    const folder = params.get("folder");
    const to = new URLSearchParams(folder ? { folder } : {});
    if (next === "container") to.set("kind", next);
    void navigate({ search: to.size > 0 ? `?${to}` : "" });
  };
  return (
    <fieldset className="flex items-center gap-1">
      <legend className="sr-only">{t("vmBuilder.container.kind")}</legend>
      {(["vm", "container"] as const).map((k) => {
        const why = k === "container" && kind !== k ? reason : null;
        return (
          <label
            key={k}
            title={why ? t(`vmBuilder.container.${why}`) : undefined}
            className="flex items-center gap-1.5 rounded-md border px-2.5 py-1 text-sm has-[:checked]:border-brand has-[:disabled]:opacity-60"
          >
            <input
              type="radio"
              name="vb-kind"
              checked={kind === k}
              disabled={why !== null}
              onChange={() => go(k)}
            />
            {t(k === "vm" ? "vmBuilder.container.vm" : "vms.container")}
          </label>
        );
      })}
      <InfoButton topic="vmForm.kind" label={t("vmBuilder.container.difference")} />
    </fieldset>
  );
}
