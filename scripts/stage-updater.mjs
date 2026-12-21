// CI 不持有更新密钥。保留应用内的执行权限和符号链接。
import fs from 'node:fs';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { appVersion, checkArchitecture, localName, root } from './release.mjs';

const [target, bundle] = process.argv.slice(2);
const version = appVersion();
const run = process.env.GITHUB_RUN_ID;
const commit = process.env.GITHUB_SHA;
if (!run || !commit || !bundle) throw Error('缺少构建信息');
const name = localName(target, version);
const folder = path.join(root, 'updates/unsigned', target);
fs.mkdirSync(folder, { recursive: true });
const file = path.join(folder, name);
if (target.startsWith('darwin')) {
  execFileSync('tar', ['-czf', file, '-C', path.join(bundle, 'macos'), 'PikaSync.app'], {
    env: { ...process.env, COPYFILE_DISABLE: '1' },
  });
  checkArchitecture(target, file);
} else {
  fs.copyFileSync(path.join(bundle, 'nsis', name), file);
}
if (!fs.statSync(file).size) throw Error('更新包为空');
const sha256 = createHash('sha256').update(fs.readFileSync(file)).digest('hex');
fs.writeFileSync(path.join(folder, 'build.json'), JSON.stringify({ target, version, run, commit, sha256 }));
