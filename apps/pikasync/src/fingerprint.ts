/** 去掉空格、短横线并转为大写，保留超长输入供校验。 */
export function normalizeFingerprint(raw: string): string {
  return raw
    .replace(/[\s-]/g, '')
    .toUpperCase();
}

/** 展示为 ABCD-EF12-3456 的分组形式，输入过程中也按 4 位分组。 */
export function formatFingerprint(raw: string): string {
  return normalizeFingerprint(raw).replace(/(.{4})(?=.)/g, '$1-');
}

export function isValidFingerprint(raw: string): boolean {
  return /^[0-9A-F]{12}$/.test(normalizeFingerprint(raw));
}
