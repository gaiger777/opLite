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

/**
 * 강화를 켤 때 채울 칸: 기밀 VM(계획 106)이면 TPM·Secure Boot를 채우지 않는다(서버 `hardened_missing`이 기밀 VM에는 둘을
 * 요구하지 않는다 — launch measurement가 펌웨어를 잰다).
 */
export function hardenedFields(v: Pick<VmFormValues, "confidential">): Partial<VmFormValues> {
  return v.confidential === "" ? HARDENED_FIELDS : { hardened: true, firmware: "uefi" };
}
