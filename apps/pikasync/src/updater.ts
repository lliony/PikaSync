// 版本检查与自动更新：封装 tauri-plugin-updater 与 tauri-plugin-process。
// 更新源：Gitee raw 的 pikasync-update.json（签名校验由 Rust 侧完成）。
import { check, type Update } from '@tauri-apps/plugin-updater';
import { relaunch } from '@tauri-apps/plugin-process';

export type UpdateErrorKind = 'network' | 'source' | 'unknown';

export interface UpdatePrefs {
  autoCheck: boolean;
  autoDownload: boolean;
}

const PREF_KEY = 'pikasync-update-prefs';
const LAST_VERSION_KEY = 'pikasync-last-version';

export function readUpdatePrefs(): UpdatePrefs {
  try {
    const raw = window.localStorage.getItem(PREF_KEY);
    if (!raw) return { autoCheck: true, autoDownload: false };
    const parsed = JSON.parse(raw) as Partial<UpdatePrefs>;
    return {
      autoCheck: typeof parsed.autoCheck === 'boolean' ? parsed.autoCheck : true,
      autoDownload: typeof parsed.autoDownload === 'boolean' ? parsed.autoDownload : false,
    };
  } catch {
    return { autoCheck: true, autoDownload: false };
  }
}

export function writeUpdatePrefs(prefs: UpdatePrefs): void {
  try {
    window.localStorage.setItem(PREF_KEY, JSON.stringify(prefs));
  } catch {
    // 忽略本地存储写入失败
  }
}

export function readLastVersion(): string | null {
  try {
    return window.localStorage.getItem(LAST_VERSION_KEY);
  } catch {
    return null;
  }
}

export function writeLastVersion(version: string): void {
  try {
    window.localStorage.setItem(LAST_VERSION_KEY, version);
  } catch {
    // 忽略本地存储写入失败
  }
}

/** 更新检查失败归类：区分网络故障、更新源/签名异常与未知错误。 */
export function classifyUpdateError(err: unknown): {
  kind: UpdateErrorKind;
  detail: string;
} {
  const raw = String(err ?? '');
  const low = raw.toLowerCase();
  if (
    /network|failed to fetch|error sending request|connection|unreachable|timeout|timed out|dns|offline|connect|socket|ssl|tls|网络/.test(
      low,
    )
  ) {
    return { kind: 'network', detail: '' };
  }
  if (
    /404|not found|no such|platform|release|manifest|parse|json|signature|pubkey|public key|endpoint|missing|unavailable|invalid|decode|deserialize|不存在|未找到|缺失/.test(
      low,
    )
  ) {
    return { kind: 'source', detail: '' };
  }
  return { kind: 'unknown', detail: raw || 'unknown error' };
}

/** 将更新异常映射为纯中文提示，避免直接暴露底层英文报错。 */
export function formatUpdateError(err: unknown): string {
  const { kind } = classifyUpdateError(err);
  if (kind === 'network') return '无法连接更新服务，请检查网络后重试。';
  if (kind === 'source') return '更新源暂不可用或签名校验未通过。';
  return '检查或安装更新失败，请稍后重试。';
}

export interface UpdateCheckResult {
  available: boolean;
  version?: string;
  notes?: string;
  update?: Update;
}

/**
 * Windows updater 在启动安装器后会退出当前进程，并由安装器负责重启应用。
 * macOS 和 Linux 需要应用显式调用 relaunch。
 */
export function shouldRelaunchAfterInstall(userAgent?: string): boolean {
  const agent = userAgent ?? (globalThis.navigator?.userAgent ?? '');
  return !/windows nt/i.test(agent);
}

export async function checkForUpdate(): Promise<UpdateCheckResult> {
  const update = await check();
  if (update) {
    return {
      available: true,
      version: update.version,
      notes: update.body ?? '',
      update,
    };
  }
  return { available: false };
}

export async function downloadUpdate(
  update: Update,
  onProgress?: (downloaded: number, total: number) => void,
): Promise<void> {
  let downloaded = 0;
  let total = 0;
  await update.download((event) => {
    if (event.event === 'Started') {
      downloaded = 0;
      total = event.data.contentLength ?? 0;
      onProgress?.(0, total);
    } else if (event.event === 'Progress') {
      downloaded += event.data.chunkLength;
      onProgress?.(downloaded, total);
    } else if (event.event === 'Finished') {
      const done = total > 0 ? total : downloaded;
      onProgress?.(done, done);
    }
  });
}

export async function installAndRelaunch(update: Update): Promise<void> {
  await update.install();
  if (shouldRelaunchAfterInstall()) await relaunch();
}

export async function downloadAndInstall(
  update: Update,
  onProgress?: (downloaded: number, total: number) => void,
): Promise<void> {
  let downloaded = 0;
  let total = 0;
  await update.downloadAndInstall((event) => {
    if (event.event === 'Started') {
      downloaded = 0;
      total = event.data.contentLength ?? 0;
      onProgress?.(0, total);
    } else if (event.event === 'Progress') {
      downloaded += event.data.chunkLength;
      onProgress?.(downloaded, total);
    } else if (event.event === 'Finished') {
      const done = total > 0 ? total : downloaded;
      onProgress?.(done, done);
    }
  });
  if (shouldRelaunchAfterInstall()) await relaunch();
}
