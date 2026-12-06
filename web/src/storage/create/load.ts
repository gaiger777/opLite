// 스토리지 만들기 조각의 문(만들기 개편 CX-3): 목록 화면은 이 파일을 `import()`로만 부른다 — 작성기·빠른 카드와 흐름 문구
// (`storageCreate.*` — `i18n/`)는 처음 열 때 받는다. 설계 §12의 맨 위 키 `create.<kind>`는 첫 화면 문구의 `create.pool`(만들기 메뉴 글)과
// 부딪혀 흐름 묶음 이름(`storageCreate`)을 맨 위 키로 둔다.
import { loadComposerStrings } from "@/composer/strings";
import i18n from "@/i18n";

export async function loadStorageCreateStrings(): Promise<void> {
  if (i18n.exists("storageCreate.pool.sentence", { lng: "en" })) {
    return;
  }
  const [en, ko] = await Promise.all([import("./i18n/en.json"), import("./i18n/ko.json")]);
  i18n.addResourceBundle("en", "translation", en.default, false, false);
  i18n.addResourceBundle("ko", "translation", ko.default, false, false);
}

const strings = () => Promise.all([loadComposerStrings(), loadStorageCreateStrings()]);

export async function loadPoolCreate() {
  const [m] = await Promise.all([import("./PoolCreate"), strings()]);
  return { default: m.PoolCreate };
}

export async function loadStoreCreate() {
  const [m] = await Promise.all([import("./StoreCreate"), strings()]);
  return { default: m.StoreCreate };
}

export async function loadVolumeCard() {
  const [m] = await Promise.all([import("./VolumeCard"), strings()]);
  return { default: m.VolumeCard };
}

export async function loadImageCard() {
  const [m] = await Promise.all([import("./ImageCard"), strings()]);
  return { default: m.ImageCard };
}
