import assert from 'node:assert/strict';
import { describe, it } from 'node:test';
import {
  formatFingerprint,
  isValidFingerprint,
  normalizeFingerprint,
} from '../src/fingerprint.ts';

describe('fingerprint 显示与输入规整', () => {
  it('展示为 4 位一组的分组形式', () => {
    assert.equal(formatFingerprint('A1B2C3D4E5F6'), 'A1B2-C3D4-E5F6');
    assert.equal(formatFingerprint('a1b2c3d4e5f6'), 'A1B2-C3D4-E5F6');
    assert.equal(formatFingerprint('A1B2-C3D4-E5F6'), 'A1B2-C3D4-E5F6');
    assert.equal(formatFingerprint(''), '');
    assert.equal(formatFingerprint('A1'), 'A1');
  });

  it('输入时忽略空格、短横线与大小写，拒绝超长输入', () => {
    assert.equal(normalizeFingerprint(' a1b2 c3d4-e5f6 '), 'A1B2C3D4E5F6');
    assert.equal(isValidFingerprint('A1B2-C3D4-E5F6-FFFF'), false);
    assert.equal(isValidFingerprint('123456789ABCxyz'), false);
  });

  it('校验 12 位十六进制', () => {
    assert.equal(isValidFingerprint('a1b2-c3d4-e5f6'), true);
    assert.equal(isValidFingerprint('A1B2C3D4E5F'), false);
    assert.equal(isValidFingerprint('A1B2C3D4E5FG'), false);
    assert.equal(isValidFingerprint(''), false);
  });
});
