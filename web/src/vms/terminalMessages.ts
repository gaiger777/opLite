/** 노드가 받는 가장 큰 열과 줄 */
const MAX_SIZE = 1000;
const MAX_KEYS = 0xffff;

function message(kind: number, body: number[], extra: Uint8Array = new Uint8Array()) {
  const out = new Uint8Array(1 + body.length * 2 + extra.length);
  const view = new DataView(out.buffer);
  view.setUint8(0, kind);
  body.forEach((n, i) => view.setUint16(1 + i * 2, n));
  out.set(extra, 1 + body.length * 2);
  return out;
}

/** 컨테이너 콘솔에 보내는 글자. 메시지의 꼴은 노드의 `container/console.rs`와 같다. */
export function keyMessages(text: string) {
  const bytes = new TextEncoder().encode(text);
  const out = [];
  for (let at = 0; at < bytes.length; at += MAX_KEYS) {
    const part = bytes.subarray(at, at + MAX_KEYS);
    out.push(message(0, [part.length], part));
  }
  return out;
}

/** 컨테이너 콘솔의 화면 크기 */
export function sizeMessage(cols: number, rows: number) {
  return message(
    1,
    [cols, rows].map((n) => Math.min(Math.max(n, 1), MAX_SIZE)),
  );
}
