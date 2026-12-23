import { appVersion, validateManifest } from '../../../scripts/release.mjs';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { describe, it } from 'node:test';
import { fileURLToPath } from 'node:url';
import {
  CHANGELOG,
  findEntry,
  resolveUpdateChangelogText,
  shouldShowWhatsNew,
} from '../src/changelog.ts';
import {
  classifyUpdateError,
  formatUpdateError,
  shouldRelaunchAfterInstall,
} from '../src/updater.ts';

const appRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const repoRoot = path.resolve(appRoot, '../..');
const readJson = (file) => JSON.parse(fs.readFileSync(file, 'utf8'));

describe('changelog 数据与逻辑', () => {
  it('版本号唯一、日期为降序 ISO 且至少含有一条内容', () => {
    const versions = CHANGELOG.map((entry) => entry.version);
    assert.ok(versions.length > 0);
    assert.equal(new Set(versions).size, versions.length);
    const dates = CHANGELOG.map((entry) => entry.date);
    assert.deepEqual([...dates].sort().reverse(), dates);
    for (const entry of CHANGELOG) {
      assert.match(entry.date, /^\d{4}-\d{2}-\d{2}$/);
      assert.ok(entry.added.length + entry.fixed.length > 0);
    }
  });

  it('findEntry 精确匹配且忽略前导 v', () => {
    assert.equal(findEntry(CHANGELOG[0].version)?.version, CHANGELOG[0].version);
    assert.equal(findEntry(`v${CHANGELOG[0].version}`)?.version, CHANGELOG[0].version);
    assert.equal(findEntry('9.9.9'), null);
  });

  it('shouldShowWhatsNew 仅在升级到有记录的新版本时返回 true', () => {
    assert.equal(shouldShowWhatsNew(CHANGELOG[0].version, null), false);
    assert.equal(shouldShowWhatsNew(CHANGELOG[0].version, undefined), false);
    assert.equal(shouldShowWhatsNew(CHANGELOG[0].version, CHANGELOG[0].version), false);
    assert.equal(shouldShowWhatsNew(CHANGELOG[0].version, '0.0.1'), true);
    assert.equal(shouldShowWhatsNew('9.9.9', '0.1.0'), false);
    assert.equal(shouldShowWhatsNew('', '0.1.0'), false);
  });

  it('resolveUpdateChangelogText 优先使用远端实质说明，占位符时回退内置日志', () => {
    assert.equal(
      resolveUpdateChangelogText('0.1.0', '• 新增批量导出\n• 修复重连'),
      '• 新增批量导出\n• 修复重连',
    );
    const fromEmpty = resolveUpdateChangelogText('0.1.0', '');
    assert.match(fromEmpty, /新增功能：/);
    assert.match(fromEmpty, /• /);
    assert.equal(resolveUpdateChangelogText('v0.1.0', 'PikaSync v0.1.0'), fromEmpty);
  });
});

describe('updater 错误分类与文案', () => {
  it('区分网络异常、更新源/签名异常与未知错误', () => {
    assert.equal(
      classifyUpdateError(new Error('failed to fetch: network connection timed out')).kind,
      'network',
    );
    assert.equal(classifyUpdateError('http status 404 not found').kind, 'source');
    assert.equal(classifyUpdateError('failed to verify signature').kind, 'source');
    assert.equal(classifyUpdateError('public key missing').kind, 'source');
    const unknown = classifyUpdateError('unexpected boom');
    assert.equal(unknown.kind, 'unknown');
    assert.equal(unknown.detail, 'unexpected boom');
    assert.equal(classifyUpdateError(undefined).detail, 'unknown error');
  });

  it('formatUpdateError 返回纯中文提示，不透传底层英文异常', () => {
    assert.equal(
      formatUpdateError(new Error('Something went wrong in Rust')),
      '检查或安装更新失败，请稍后重试。',
    );
    assert.equal(
      formatUpdateError('platform not found'),
      '更新源暂不可用或签名校验未通过。',
    );
    assert.equal(
      formatUpdateError('network offline'),
      '无法连接更新服务，请检查网络后重试。',
    );
  });
});

describe('updater 平台重启行为', () => {
  it('Windows 交给安装器重启，其他平台由应用重启', () => {
    assert.equal(
      shouldRelaunchAfterInstall(
        'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36',
      ),
      false,
    );
    assert.equal(
      shouldRelaunchAfterInstall('Mozilla/5.0 (Macintosh; Intel Mac OS X 13_0)'),
      true,
    );
    assert.equal(shouldRelaunchAfterInstall('Mozilla/5.0 (X11; Linux x86_64)'), true);
  });
});

describe('版本、日志与更新清单一致性', () => {
  it('桌面配置与日志一致，线上清单允许滞后', () => {
    const tauri = readJson(path.join(appRoot, 'src-tauri/tauri.conf.json'));
    const changelogMd = fs.readFileSync(path.join(repoRoot, 'CHANGELOG.md'), 'utf8');
    const manifest = readJson(path.join(repoRoot, 'pikasync-update.json'));

    const version = appVersion();
    assert.equal(CHANGELOG[0].version, version);
    assert.ok(changelogMd.includes(`## v${version}`));
    validateManifest(manifest, version, 'development');
    assert.equal(tauri.plugins.updater.requireSignedVersion, true);
    assert.deepEqual(tauri.plugins.updater.endpoints, [
      'https://gitee.com/llliony/pika-sync/raw/main/pikasync-update.json',
    ]);
  });
});
