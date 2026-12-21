import assert from 'node:assert/strict';
import { test } from 'node:test';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('../../../', import.meta.url));
const release = () => import('../../../scripts/release.mjs');
const current = () => JSON.parse(fs.readFileSync(path.join(root, 'pikasync-update.json')));
const workflow = fs.readFileSync(path.join(root, '.github/workflows/build-desktop.yml'), 'utf8');

test('CI 只构建待签名文件，三个目标均不读取更新密钥', () => {
  assert.doesNotMatch(workflow, /TAURI_SIGNING|secrets\.|signer sign/);
  assert.match(workflow, /createUpdaterArtifacts":false/);
  for (const target of ['darwin-aarch64','darwin-x86_64','windows-x86_64']) {
    assert.ok(workflow.includes('platform: ' + target));
  }
  assert.match(workflow, /stage-updater.mjs/);
  assert.match(workflow, /name: unsigned-\$\{\{ matrix.platform/);
});

test('仅接受当前提交的主分支或版本标签成功构建', async () => {
  const { checkRun } = await import('../../../scripts/local-sign.mjs');
  const run = { id: 123, path: '.github/workflows/build-desktop.yml', event: 'push',
    head_repository: { full_name: 'lliony/PikaSync' }, head_branch: 'main',
    head_sha: 'abc', conclusion: 'success' };
  const check = overrides => checkRun({ ...run, ...overrides }, '123', 'abc', '1.2.3');
  check({});
  check({ head_branch: 'v1.2.3' });
  for (const change of [{ id: 1 }, { event: 'pull_request' }, { head_branch: 'v1.2.2' },
    { head_sha: 'other' }, { path: 'other' }, { head_repository: null }, { conclusion: 'failure' }]) {
    assert.throws(() => check(change));
  }
});

test('本机签名前拒绝混入其他批次、版本、平台、提交或被修改的文件', async t => {
  const { checkInput } = await import('../../../scripts/local-sign.mjs');
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pika-input-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const file = path.join(dir, 'PikaSync_1.2.3_x64-setup.exe');
  fs.writeFileSync(file, 'abc');
  const expected = { target: 'windows-x86_64', version: '1.2.3', run: '123', commit: 'abc' };
  const meta = { ...expected, sha256: 'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad' };
  const check = () => checkInput(file, expected);
  for (const field of Object.keys(meta)) {
    fs.writeFileSync(path.join(dir, 'build.json'), JSON.stringify({ ...meta, [field]: 'other' }));
    assert.throws(check);
  }
  fs.writeFileSync(path.join(dir, 'build.json'), JSON.stringify(meta));
  check();
  fs.appendFileSync(file, 'bad');
  assert.throws(check);
});

test('开发允许线上版本落后，正式候选版本必须一致', async () => {
  const { validateManifest } = await release();
  const live = current();
  validateManifest(live, '99.0.0', 'development');
  assert.throws(() => validateManifest(live, '99.0.0', 'release'), /版本/);
  assert.throws(() => validateManifest(live, '0.0.0', 'development'), /版本/);
  validateManifest(live, live.version, 'release');
});

test('拦截缺平台、签名为空、旧版本签名和平台链接互换', async () => {
  const { validateManifest } = await release();
  for (const change of [
    p => delete p['darwin-x86_64'],
    p => { p['windows-x86_64'].signature = ' '; },
    p => { p['darwin-aarch64'].url = p['darwin-x86_64'].url; },
    p => {
      const asset = p['darwin-aarch64'];
      const raw = Buffer.from(asset.signature, 'base64').toString();
      asset.signature = Buffer.from(raw.replace(/version:[^\n]+/, 'version:0.0.0')).toString('base64');
    },
  ]) {
    const live = current();
    change(live.platforms);
    assert.throws(() => validateManifest(live, live.version, 'release'));
  }
});

test('一次收齐三平台，缺文件、空包或重复架构时终止，补齐可重试', async t => {
  const { collectArtifacts } = await release();
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pika-release-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const live = current();
  const collect = () => collectArtifacts(dir, live.version);
  for (const [target, asset] of Object.entries(live.platforms)) {
    const folder = path.join(dir, target);
    fs.mkdirSync(folder);
    const name = target.startsWith('darwin') ? 'PikaSync.app.tar.gz' : path.basename(asset.url);
    fs.writeFileSync(path.join(folder, name), target);
    fs.writeFileSync(path.join(folder, name + '.sig'), asset.signature);
  }
  const arm = path.join(dir, 'darwin-aarch64/PikaSync.app.tar.gz');
  fs.unlinkSync(arm + '.sig');
  assert.throws(collect);
  fs.writeFileSync(arm + '.sig', '  ');
  assert.throws(collect, /签名/);
  fs.writeFileSync(arm + '.sig', live.platforms['darwin-aarch64'].signature);
  fs.writeFileSync(arm, '');
  assert.throws(collect);
  fs.writeFileSync(arm, 'darwin-x86_64');
  assert.throws(collect);
  fs.writeFileSync(arm, 'darwin-aarch64');
  assert.deepEqual(collect().platforms, live.platforms);
});

test('发布遇到 404 或附件内容不一致时保留根清单，重试成功才替换', async t => {
  const { promoteManifest } = await release();
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pika-promote-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const dest = path.join(dir, 'pikasync-update.json');
  const candidate = current();
  const old = JSON.stringify(candidate).replaceAll(candidate.version, '0.0.1');
  const live = JSON.parse(old);
  for (const entry of Object.values(live.platforms)) {
    const text = Buffer.from(entry.signature, 'base64').toString().replaceAll(candidate.version, '0.0.1');
    entry.signature = Buffer.from(text).toString('base64');
  }
  const original = JSON.stringify(live);
  fs.writeFileSync(dest, original);
  const files = Object.keys(candidate.platforms).map(target => {
    const file = path.join(dir, target);
    fs.writeFileSync(file, candidate.platforms[target].url);
    return { file };
  });
  for (const status of [404, 200]) {
    await assert.rejects(promoteManifest(dest, candidate, files, async url =>
      url.includes('-x64.app') ? new Response('wrong', { status }) : new Response(url)));
    assert.equal(fs.readFileSync(dest, 'utf8'), original);
  }
  await assert.rejects(promoteManifest(dest, candidate, files, async url =>
    new Response(url.slice(0, -1))), /不完整/);
  assert.equal(fs.readFileSync(dest, 'utf8'), original);
  await promoteManifest(dest, candidate, files, async url => new Response(url));
  assert.deepEqual(JSON.parse(fs.readFileSync(dest)), candidate);
  await assert.rejects(promoteManifest(dest, candidate, files, async url => new Response(url)), /覆盖/);
});

test('临时密钥批量签名绑定版本，保留原文件并拒绝错配公钥', async t => {
  const { signFiles } = await import('../../../scripts/local-sign.mjs');
  const { execFileSync } = await import('node:child_process');
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pika-signer-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const key = path.join(dir, 'test.key');
  const cli = path.join(root, 'apps/pikasync/node_modules/@tauri-apps/cli/tauri.js');
  execFileSync(process.execPath, [cli, 'signer', 'generate', '--ci', '-p', '', '-w', key], { stdio: 'ignore' });
  const pub = fs.readFileSync(key + '.pub', 'utf8').trim();
  const files = ['arm', 'intel', 'windows'].map(name => path.join(dir, name));
  for (const file of files) fs.writeFileSync(file, 'sample');
  assert.throws(() => signFiles(files, '1.2.3', key, 'wrong', ''), /公钥/);
  assert.ok(files.every(file => !fs.existsSync(file + '.sig')));
  signFiles(files, '1.2.3', key, pub, '');
  for (const file of files) {
    assert.equal(fs.readFileSync(file, 'utf8'), 'sample');
    const signature = Buffer.from(fs.readFileSync(file + '.sig', 'utf8'), 'base64').toString();
    assert.ok(signature.includes('\tfile:' + path.basename(file) + '\tversion:1.2.3'));
  }
});

test('拒绝将候选清单内的本机附加字段或无效日期写入公开清单', async () => {
  const { validateManifest } = await release();
  for (const change of [
    manifest => { manifest.localPath = 'private'; },
    manifest => { manifest.pub_date = 'invalid'; },
    manifest => { manifest.platforms['darwin-aarch64'].localPath = 'private'; },
  ]) {
    const manifest = current();
    change(manifest);
    assert.throws(() => validateManifest(manifest, manifest.version, 'release'));
  }
});
