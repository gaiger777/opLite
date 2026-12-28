// 역할 화면의 문구(역할 설명과 권한마다의 이름·설명): 첫 화면 묶음에 넣지 않고 권한·역할 화면의 조각과 함께 온다.
// 맨 위 키 `roleInfo` 하나라 얕게 더한다. 권한 설명의 키는 `roleInfo.privilege.<권한 이름>`이다.
import i18n from "@/i18n";
import en from "@/permissions/i18n/en.json";
import ko from "@/permissions/i18n/ko.json";

i18n.addResourceBundle("en", "translation", en, false, false);
i18n.addResourceBundle("ko", "translation", ko, false, false);
