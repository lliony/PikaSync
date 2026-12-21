#!/usr/bin/env node
import fs from 'node:fs';
import path from 'node:path';
import { downloadAndSign } from './local-sign.mjs';
import {
  appVersion, checkArchitecture, collectArtifacts, promoteManifest, root,
  validateManifest, verifyFiles, writeManifest,
} from './release.mjs';

// 仅签名进程需要密码，避免 Git、GitHub CLI、tar 和 Cargo 继承签名凭据。
const password = process.env.TAURI_SIGNING_PRIVATE_KEY_PASSWORD ?? '';
delete process.env.TAURI_SIGNING_PRIVATE_KEY_PASSWORD;
delete process.env.TAURI_SIGNING_PRIVATE_KEY;
delete process.env.TAURI_SIGNING_PRIVATE_KEY_PATH;

const version = appVersion();
const [arg, mode, run, ...extra] = process.argv.slice(2);
const output = 'pikasync-update.json';
const livePath = path.join(root, output);
const updates = path.join(root, 'updates');
if (arg?.replace(/^v/, '') !== version || extra.length ||
    (mode !== undefined && (!['--sign', '--promote'].includes(mode) || !/^[1-9]\d*$/.test(run)))) {
  throw Error('用法：node scripts/make-update-manifest.mjs <版本号> [--sign 或 --promote <运行编号>]');
}
const notes = fs.readFileSync(path.join(root, 'CHANGELOG.md'), 'utf8')
  .split(/^## /m).find(s => s.startsWith(`v${version}（`) || s.startsWith(`v${version} `))
  ?.split('\n').slice(1).join('\n').trim().replace(/\r\n/g, '\n');
if (!notes) throw Error('缺少版本说明');

const dest = run ? path.join(updates, 'run-' + run) : updates;
const signing = mode === '--sign';
if (signing) {
  const live = JSON.parse(fs.readFileSync(livePath));
  validateManifest(live, version, 'development');
  if (live.version === version) throw Error('请先提升应用版本，不能重签已发布版本');
  if (fs.existsSync(dest)) throw Error('该批次已有签名结果，请核对原目录');
  fs.mkdirSync(updates, { recursive: true });
}

// 在独立临时目录完成整批签名和验签，失败时不留下半套候选文件。
const dir = signing ? fs.mkdtempSync(path.join(updates, '.sign-')) : dest;
try {
  if (signing) downloadAndSign(dir, run, version, password);
  const { files, platforms } = collectArtifacts(dir, version);
  const manifest = { version, notes, pub_date: new Date().toISOString(), platforms };
  validateManifest(manifest, version, 'release');
  verifyFiles(files, version);
  for (const [index, target] of Object.keys(platforms).entries()) {
    checkArchitecture(target, files[index].file);
  }
  if (mode === '--promote') {
    const candidate = JSON.parse(fs.readFileSync(path.join(dir, output)));
    validateManifest(candidate, version, 'release');
    if (JSON.stringify(candidate.platforms) !== JSON.stringify(platforms) || candidate.notes !== notes) {
      throw Error('签名后附件或版本说明发生变化，请复核');
    }
    await promoteManifest(livePath, candidate, files);
    console.log('已核验远端附件并更新本地根清单，未提交或推送。');
  } else {
    writeManifest(path.join(dir, output), manifest);
    if (signing) fs.renameSync(dir, dest);
    console.log(`三平台验签通过，候选清单位于 ${path.join(dest, output)}`);
  }
} finally {
  if (signing && fs.existsSync(dir)) fs.rmSync(dir, { recursive: true });
}
