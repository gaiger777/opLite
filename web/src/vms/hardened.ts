// 강화 VM(계획 104 §5): 기능 이름과 강화 스위치가 채우는 칸. VM 만들기 스위치·VM 고치기 보안 카드가 함께 쓴다.
import type { VmFormValues } from "@/vms/form";

/** 서버 `node::HARDENED_VM` — 모든 노드가 알 때만 `hardened: true`를 받는다(409 `cluster_upgrading`) */
export const HARDENED_VM = "hardened-vm";

/** 강화를 켜면 채우는 폼 칸(UEFI·Secure Boot·TPM — 암호화는 VM 만들기의 암호화 칸이거나 `vm encrypt`) */
export const HARDENED_FIELDS: Pick<VmFormValues, "hardened" | "firmware" | "tpm" | "secureBoot"> = {
  hardened: true,
  firmware: "uefi",
  tpm: true,
  secureBoot: true,
};
