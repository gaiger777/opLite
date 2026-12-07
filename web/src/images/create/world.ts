// 이미지 받기 카드·작성기가 읽는 것(만들기 개편 CX-9): 받을 수 있는 풀(노드를 읽지 못하면 모두)·노드·볼륨·VM·네트워크와 템플릿 권한.
import { useList } from "@/api/live";
import { usePermissions } from "@/auth/usePermissions";
import type { DownloadWorld } from "@/images/create/download";
import type { CatalogEntry } from "@/images/images";
import { settled } from "@/networks/create/common";
import { choosablePools } from "@/storage/pools";
import { usePoolNodes } from "@/storage/usePoolNodes";

export function useDownloadWorld(entry: CatalogEntry): {
  world: DownloadWorld;
  ready: boolean;
  error: unknown;
} {
  const perms = usePermissions();
  const pools = useList("storage-pool");
  const nodes = usePoolNodes();
  const volumes = useList("volume");
  const vms = useList("vm");
  const networks = useList("network");
  return {
    world: {
      entry,
      // 노드를 읽지 못하면 거르지 않는다(서버가 막는다).
      pools: choosablePools(pools.data ?? [], nodes),
      nodes: nodes ?? [],
      volumes: volumes.data ?? [],
      vms: vms.data ?? [],
      networks: networks.data ?? [],
      // 템플릿 VM은 폴더 없이 루트에 만든다: 루트 vm.create가 있어야 한다(설계 §18).
      canTemplate: perms.has("vm.create"),
    },
    ready: settled(pools) && settled(volumes) && settled(vms) && settled(networks),
    error: pools.error,
  };
}
