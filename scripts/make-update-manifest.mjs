#!/usr/bin/env node
// 生成 PikaSync 本地更新候选清单（updates/pikasync-update.json）。
// 仅在完成对应平台签名构建后运行；审核附件与其他平台条目后再更新根目录 pikasync-update.json。
import fs from 'node:fs';
import path from 'node:path';

const version = process.argv[2]?.trim().replace(/^v/i, '');
const read = (file) => fs.readFileSync(file, 'utf8');
const appDir = 'apps/pikasync';
const config = JSON.parse(read(path.join(appDir, 'src-tauri/tauri.conf.json')));
const pkg = JSON.parse(read(path.join(appDir, 'package.json')));
const lock = JSON.parse(read(path.join(appDir, 'package-lock.json')));
const cargoToml = read(path.join(appDir, 'src-tauri/Cargo.toml'));
const cargoVersion = cargoToml.match(/^version = "([^"]+)"/m)?.[1];

if (
  !version ||
  version !== config.version ||
  version !== pkg.version ||
  version !== lock.packages?.['']?.version ||
  version !== cargoVersion
) {
  throw new Error('请输入与 apps/pikasync 各配置一致的版本号');
}

const product = config.productName;
const target = process.argv[3]?.trim() || defaultTarget();
const bundleDir = resolveBundleDir(target);
const notes = process.argv[4] || extractNotes(version);
if (!notes) {
  throw new Error(`未在 CHANGELOG.md 中找到 v${version} 的版本说明`);
}

function defaultTarget() {
  if (process.platform === 'darwin' && process.arch === 'arm64') return 'darwin-aarch64';
  if (process.platform === 'darwin' && process.arch === 'x64') return 'darwin-x86_64';
  if (process.platform === 'win32' && process.arch === 'x64') return 'windows-x86_64';
  throw new Error(`暂不支持自动推断平台：${process.platform}-${process.arch}`);
}

function resolveBundleDir(platformKey) {
  const override = process.env.PIKASYNC_BUNDLE_DIR?.trim();
  if (override) return override;
  if (platformKey === 'darwin-aarch64') return path.join(appDir, 'src-tauri/target/release/bundle');
  if (platformKey === 'darwin-x86_64') {
    const cross = path.join(appDir, 'src-tauri/target/x86_64-apple-darwin/release/bundle');
    if (fs.existsSync(cross)) return cross;
    return path.join(appDir, 'src-tauri/target/release/bundle');
  }
  if (platformKey === 'windows-x86_64') return path.join(appDir, 'src-tauri/target/release/bundle');
  return path.join(appDir, 'src-tauri/target/release/bundle');
}

function extractNotes(ver) {
  return read('CHANGELOG.md')
    .split(/^## /m)
    .find((section) => section.startsWith(`v${ver}（`) || section.startsWith(`v${ver} `))
    ?.split('\n')
    .slice(1)
    .join('\n')
    .trim()
    .replace(/\r\n/g, '\n');
}

function resolveArtifact(platformKey) {
  if (platformKey === 'darwin-aarch64') {
    return {
      artifact: path.join(bundleDir, 'macos', `${product}.app.tar.gz`),
      assetName: `${product}.app.tar.gz`,
    };
  }
  if (platformKey === 'darwin-x86_64') {
    return {
      artifact: path.join(bundleDir, 'macos', `${product}.app.tar.gz`),
      assetName: `${product}-x64.app.tar.gz`,
    };
  }
  if (platformKey === 'windows-x86_64') {
    const nsisDir = path.join(bundleDir, 'nsis');
    const found = `${product}_${version}_x64-setup.exe`;
    if (!fs.existsSync(path.join(nsisDir, found))) {
      throw new Error(`未在 ${nsisDir} 找到版本 ${version} 的 NSIS 安装包 ${found}`);
    }
    return {
      artifact: path.join(nsisDir, found),
      assetName: found,
    };
  }
  throw new Error(`不支持的平台标识：${platformKey}`);
}

const { artifact, assetName } = resolveArtifact(target);
const signature = read(`${artifact}.sig`).trim();
if (!signature || !fs.statSync(artifact).size) {
  throw new Error(`更新包或签名为空：${artifact}`);
}

const baseUrl = `https://gitee.com/llliony/pika-sync/releases/download/v${version}`;
const manifest = {
  version,
  notes,
  pub_date: new Date().toISOString(),
  platforms: {
    [target]: {
      signature,
      url: `${baseUrl}/${assetName}`,
    },
  },
};

fs.mkdirSync('updates', { recursive: true });
const outFile = 'updates/pikasync-update.json';
fs.writeFileSync(outFile, `${JSON.stringify(manifest, null, 2)}\n`);
console.log(`已生成本地候选清单 ${outFile}（平台 ${target}），未修改线上更新源。`);
