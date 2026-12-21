import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { checkArchitecture, localName, names, root } from './release.mjs';

const repo = 'lliony/PikaSync';

export function checkRun(info, run, commit, version) {
  if (String(info.id) !== run || info.head_repository?.full_name !== repo ||
      info.path !== '.github/workflows/build-desktop.yml' || info.conclusion !== 'success' ||
      !['push', 'workflow_dispatch'].includes(info.event) ||
      !['main', 'v' + version].includes(info.head_branch) || info.head_sha !== commit) {
    throw Error('仅允许签名当前提交在主分支或对应版本标签上的成功构建');
  }
}

export function checkInput(file, expected) {
  const meta = JSON.parse(fs.readFileSync(path.join(path.dirname(file), 'build.json')));
  const stat = fs.lstatSync(file);
  if (!stat.isFile() || !stat.size || fs.existsSync(file + '.sig') ||
      Object.entries(expected).some(([field, value]) => meta[field] !== value) ||
      createHash('sha256').update(fs.readFileSync(file)).digest('hex') !== meta.sha256) {
    throw Error(`构建信息或文件校验失败 ${file}`);
  }
}

export function downloadAndSign(dir, run, version, password) {
  const commit = execFileSync('git', ['rev-parse', 'HEAD'], { cwd: root, encoding: 'utf8' }).trim();
  const info = JSON.parse(execFileSync('gh', ['api', `repos/${repo}/actions/runs/${run}`]));
  checkRun(info, run, commit, version);
  const files = [];
  for (const target of Object.keys(names(version))) {
    const folder = path.join(dir, target);
    execFileSync('gh', ['run', 'download', run, '-R', repo, '-n', 'unsigned-' + target, '-D', folder]);
    const file = path.join(folder, localName(target, version));
    checkInput(file, { target, version, run, commit });
    checkArchitecture(target, file);
    files.push(file);
  }

  // 全部检查通过才调用签名工具，密钥路径仅传给本地 Tauri。
  const key = path.join(os.homedir(), '.tauri/pikasync.key');
  const config = JSON.parse(fs.readFileSync(path.join(root, 'apps/pikasync/src-tauri/tauri.conf.json')));
  signFiles(files, version, key, config.plugins.updater.pubkey, password);
}

export function signFiles(files, version, key, pubkey, password) {
  if (fs.readFileSync(key + '.pub', 'utf8').trim() !== pubkey) {
    throw Error('本地公钥与应用更新公钥不匹配');
  }
  const env = { ...process.env, TAURI_SIGNING_PRIVATE_KEY_PASSWORD: password };
  delete env.TAURI_SIGNING_PRIVATE_KEY;
  delete env.TAURI_SIGNING_PRIVATE_KEY_PATH;
  const cli = path.join(root, 'apps/pikasync/node_modules/@tauri-apps/cli/tauri.js');
  for (const file of files) {
    execFileSync(process.execPath, [cli, 'signer', 'sign', '-f', key, '--app-version', version, file], {
      env,
      stdio: ['ignore', 'ignore', 'inherit'],
    });
  }
}
