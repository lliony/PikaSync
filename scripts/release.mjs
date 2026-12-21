import fs from 'node:fs';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

export const root = fileURLToPath(new URL('../', import.meta.url));
const app = path.join(root, 'apps/pikasync');
const read = file => fs.readFileSync(path.join(app, file), 'utf8');
const json = file => JSON.parse(read(file));

export function appVersion() {
  const version = json('package.json').version;
  const lock = json('package-lock.json');
  const versions = [
    lock.version, lock.packages[''].version, json('src-tauri/tauri.conf.json').version,
    read('src-tauri/Cargo.toml').match(/^version = "([^"]+)"/m)?.[1],
    read('src-tauri/Cargo.lock').match(/^name = "pikasync-app"\r?\nversion = "([^"]+)"/m)?.[1],
  ];
  if (versions.some(v => v !== version)) throw Error('桌面端配置与锁文件版本不一致');
  return version;
}

export function names(version) {
  return {
    'darwin-aarch64': 'PikaSync.app.tar.gz',
    'darwin-x86_64': 'PikaSync-x64.app.tar.gz',
    'windows-x86_64': `PikaSync_${version}_x64-setup.exe`,
  };
}

export function localName(target, version) {
  if (!Object.hasOwn(names(version), target)) throw Error('未知更新平台');
  return target.startsWith('darwin') ? 'PikaSync.app.tar.gz' : names(version)[target];
}

function url(version, name) {
  return `https://gitee.com/llliony/pika-sync/releases/download/v${version}/${name}`;
}

function parts(version) {
  if (typeof version !== 'string' || !/^\d+\.\d+\.\d+$/.test(version)) throw Error('版本格式错误');
  return version.split('.').map(Number);
}

export function validateManifest(manifest, expected, mode) {
  const { version, platforms } = manifest;
  if (Object.keys(manifest).some(key => !['version', 'notes', 'pub_date', 'platforms'].includes(key)) ||
      typeof manifest.notes !== 'string' || !manifest.notes.trim() ||
      typeof manifest.pub_date !== 'string' || !Number.isFinite(Date.parse(manifest.pub_date))) {
    throw Error('清单包含非公开字段或缺少有效的发布信息');
  }
  const local = parts(expected);
  const delta = parts(version).map((n, i) => n - local[i]).find(n => n !== 0);
  if (version !== expected && !(mode === 'development' && delta < 0)) {
    throw Error('更新清单版本与发布阶段不符');
  }
  const assets = names(version);
  if (Object.keys(platforms).length !== Object.keys(assets).length) throw Error('更新平台不完整');
  for (const [target, name] of Object.entries(assets)) {
    const entry = platforms[target];
    if (entry?.url !== url(version, name)) throw Error(`${target} 更新地址错误`);
    if (Object.keys(entry).some(key => !['url', 'signature'].includes(key))) {
      throw Error(`${target} 包含非公开字段`);
    }
    const raw = Buffer.from(entry.signature, 'base64');
    const lines = raw.toString().trim().split(/\r?\n/);
    if (raw.toString('base64') !== entry.signature || lines.length !== 4 ||
        !lines[2].startsWith('trusted comment: ') ||
        !lines[2].endsWith('\tfile:' + localName(target, version) + '\tversion:' + version)) {
      throw Error(`${target} 缺少有效的版本签名`);
    }
  }
}

export function readArtifact(file) {
  const stat = fs.statSync(file);
  if (!stat.isFile() || !stat.size) throw Error(`更新包为空 ${file}`);
  const encoded = fs.readFileSync(file + '.sig', 'utf8').trim();
  const bytes = Buffer.from(encoded, 'base64');
  if (!encoded || bytes.toString('base64') !== encoded) throw Error(`更新签名格式错误 ${file}`);
  return { file, signature: bytes.toString(), encoded };
}

export function collectArtifacts(dir, version) {
  const platforms = {};
  const files = [];
  for (const [target, name] of Object.entries(names(version))) {
    const file = path.join(dir, target, localName(target, version));
    const artifact = readArtifact(file);
    platforms[target] = { url: url(version, name), signature: artifact.encoded };
    files.push(artifact);
  }
  if (fs.readFileSync(files[0].file).equals(fs.readFileSync(files[1].file))) {
    throw Error('两种 macOS 架构的更新包重复');
  }
  return { platforms, files };
}

export function verifyFiles(files, version) {
  const config = json('src-tauri/tauri.conf.json');
  const key = Buffer.from(config.plugins.updater.pubkey, 'base64').toString();
  execFileSync('cargo', ['run', '--locked', '--quiet', '--example', 'verify_update'], {
    cwd: path.join(app, 'src-tauri'), input: JSON.stringify({ key, version, files }),
    stdio: ['pipe', 'inherit', 'inherit'],
  });
}

export function writeManifest(dest, manifest) {
  const temp = dest + '.' + process.pid + '.tmp';
  fs.writeFileSync(temp, JSON.stringify(manifest, null, 2) + '\n', { flag: 'wx' });
  fs.renameSync(temp, dest);
}

export async function promoteManifest(dest, manifest, files, download = fetch) {
  const original = fs.readFileSync(dest, 'utf8');
  const live = JSON.parse(original);
  validateManifest(live, manifest.version, 'development');
  if (live.version === manifest.version) throw Error('请勿覆盖已发布版本');
  await Promise.all(Object.values(manifest.platforms).map(async ({ url }, i) => {
    const expected = fs.readFileSync(files[i].file);
    const response = await download(url, { signal: AbortSignal.timeout(300000) });
    if (response.status !== 200 || !response.body) throw Error(`附件不可用 ${url}`);
    let offset = 0;
    for await (const chunk of response.body) {
      if (!expected.subarray(offset, offset + chunk.length).equals(chunk)) {
        throw Error(`线上附件与已验签文件不一致 ${url}`);
      }
      offset += chunk.length;
    }
    if (offset !== expected.length) throw Error(`线上附件不完整 ${url}`);
  }));
  if (fs.readFileSync(dest, 'utf8') !== original) throw Error('下载期间根清单发生变化，请重新核对');
  writeManifest(dest, manifest);
}

export function checkArchitecture(target, file) {
  if (!target.startsWith('darwin')) return;
  const binary = execFileSync('tar', ['-xOf', file, 'PikaSync.app/Contents/MacOS/pikasync-app'],
    { maxBuffer: 128 * 1024 * 1024 });
  // 两份独立的 64 位 Mach-O 包必须与更新目标对应。
  const cpu = target === 'darwin-aarch64' ? 0x0100000c : 0x01000007;
  if (binary.readUInt32LE(0) !== 0xfeedfacf || binary.readUInt32LE(4) !== cpu) {
    throw Error(`${target} 更新包架构错误`);
  }
}
