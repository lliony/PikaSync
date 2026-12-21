// 应用内更新日志：本文件是界面展示更新内容的唯一手工编辑点。
// 根目录 CHANGELOG.md 供 GitHub Release 与清单脚本引用，发版时两处同步。
export interface ChangelogEntry {
  version: string;
  /** 发布日期，ISO 格式 YYYY-MM-DD */
  date: string;
  added: string[];
  fixed: string[];
}

export const CHANGELOG: ChangelogEntry[] = [
  {
    version: '0.1.3',
    date: '2026-12-22',
    added: [
      '手机多选文件后可选择下载一个 ZIP，默认仍逐个接收原文件。',
      '新增下载核对和补下载入口，提示浏览器可能逐个要求确认。',
    ],
    fixed: [
      '修复手机端下载尚未保存就提示传输成功的问题。',
      '优化批量接收的首次请求和文件预读，减少等待。',
      '修复共享清单变更导致下载权限异常的问题。撤销授权或替换共享后，停止旧任务。',
      '修复附近电脑列表显示本机的问题，改进直连指纹的粘贴和校验。',
    ],
  },
  {
    version: '0.1.2',
    date: '2026-12-20',
    added: ['内核 crate 更名为 pikasync，桌面端预设与 mDNS 服务同步改为 pikasync 命名。'],
    fixed: [
      '修复建批扫描与大文件完成校验超过 600 秒被误判过期的问题。',
      '修复并发重复完成请求返回错误的问题，完成接口保持幂等。',
      '手机共享列表在内容变化时同步更新。',
      '修复 Windows 接收目录校验失败，导致文件传输准备阶段返回 400 的问题。',
    ],
  },
  {
    version: '0.1.1',
    date: '2026-12-19',
    added: [
      '启用在线自动更新：配置 minisign 签名公钥并开启更新产物签名构建。',
      '启动时与后台定时检查更新，默认仅检查并在有新版本时提示，支持手动下载与安装。',
    ],
    fixed: ['未配置签名时界面保持只读，签名配置完成后可自动下载并安装更新。'],
  },
  {
    version: '0.1.0',
    date: '2026-12-19',
    added: [
      '支持手机、iPad 与浏览器通过扫码或 6 位 PIN 免安装连接，核对短码后可选允许双向互传或仅接收。',
      '支持桌面端与手机 / Web 共享区独立管理，以及电脑之间的 TLS 加密直连传输。',
      '支持拖拽或选择文件与目录、接收目录校验与断点续传元数据记录。',
      '新增应用版本展示、更新检查、自动更新与内置更新日志弹窗（在线更新待配置签名密钥后开放）。',
    ],
    fixed: ['初始版本基线，尚未开放在线更新安装包分发。'],
  },
];

export function findEntry(version: string): ChangelogEntry | null {
  const clean = version.trim().replace(/^v/i, '');
  return CHANGELOG.find((entry) => entry.version === clean) ?? null;
}

/**
 * 提取用于更新提示或弹窗展示的更新日志文本：
 * 1. 若清单 notes/body 有实质内容（且不是默认占位符 `PikaSync vX.Y.Z`），优先使用它；
 * 2. 否则从内置 CHANGELOG 查找对应版本（或最新条目）组装「新增功能 / 修复与优化」清单。
 */
export function resolveUpdateChangelogText(
  version: string,
  remoteBody: string | null | undefined,
): string {
  const cleanVer = version.trim().replace(/^v/i, '');
  const trimmed = (remoteBody ?? '').trim();
  const lower = trimmed.toLowerCase();
  const isPlaceholder =
    !trimmed ||
    lower === `pikasync v${cleanVer.toLowerCase()}` ||
    lower === `v${cleanVer.toLowerCase()}`;
  if (!isPlaceholder) {
    return trimmed;
  }
  const entry = findEntry(cleanVer) ?? CHANGELOG[0];
  if (!entry) return trimmed;
  const blocks: string[] = [];
  if (entry.added.length > 0) {
    blocks.push(`新增功能：\n${entry.added.map((line) => `• ${line}`).join('\n')}`);
  }
  if (entry.fixed.length > 0) {
    blocks.push(`修复与优化：\n${entry.fixed.map((line) => `• ${line}`).join('\n')}`);
  }
  return blocks.join('\n\n');
}

/** 距上次启动版本有变化且新版有日志条目时弹「新版本内容」；首次安装与同版本启动不弹。 */
export function shouldShowWhatsNew(
  current: string | null | undefined,
  stored: string | null | undefined,
): boolean {
  if (!current || !stored) return false;
  return current !== stored && findEntry(current) != null;
}
