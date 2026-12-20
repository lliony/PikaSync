const LENGTH = 12;

/** 去掉空格、短横线并转为大写，最多保留 12 位十六进制字符。 */
export function normalizeFingerprint(raw: string): string {
  return raw
    .replace(/[\s-]/g, '')
    .toUpperCase()
    .slice(0, LENGTH);
}

/** 展示为 ABCD-EF12-3456 的分组形式，输入过程中也按 4 位分组。 */
export function formatFingerprint(raw: string): string {
  return normalizeFingerprint(raw).replace(/(.{4})(?=.)/g, '$1-');
}

export function isValidFingerprint(raw: string): boolean {
  return /^[0-9A-F]{12}$/.test(normalizeFingerprint(raw));
}
