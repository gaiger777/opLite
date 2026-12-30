/** 줄 앞의 이름("잠금 모드: …"). 번호가 붙은 줄("① …: …")은 이름이 아니라 순서다. */
const TERM = /^([^:.\d①-⑳][^:.]{0,29}): (.+)$/;

/** 가운뎃점 앞에서는 줄을 바꾸지 않는다("노드·VM"의 "·"가 줄 머리에 오지 않게) */
const glue = (text: string) => text.replace(/·/g, "\u2060·");

/** 도움말의 긴 글: 줄마다 한 문단, "이름: 설명" 꼴의 줄은 이름을 굵게(여러 줄일 때만 — 한 문장 안의 쌍점은 그대로) */
export function HelpText({ text }: { text: string }) {
  const lines = text.split("\n");
  return (
    <div className="flex flex-col gap-1 break-keep">
      {lines.map((line, i) => {
        const term = lines.length > 1 ? TERM.exec(line) : null;
        return (
          <p key={i}>
            {term ? (
              <>
                <strong className="font-medium text-foreground">{glue(term[1]!)}</strong>:{" "}
                {glue(term[2]!)}
              </>
            ) : (
              glue(line)
            )}
          </p>
        );
      })}
    </div>
  );
}
