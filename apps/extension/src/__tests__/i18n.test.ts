import { describe, expect, it } from 'vitest';
import { SUPPORTED_LANGS, pickLang, translate, translatedKeys, type MsgKey } from '../shared/i18n';

function placeholders(str: string): string[] {
  return [...str.matchAll(/\{(\w+)\}/g)].map((m) => m[1]).sort();
}

describe('i18n', () => {
  it('follows navigator.language across all 8 supported languages and falls back to English', () => {
    for (const l of ['zh', 'zh-CN', 'zh-Hans', 'zh-Hans-CN', 'ZH_cn', 'zh-SG']) expect(pickLang(l)).toBe('zh-CN');
    for (const l of ['zh-TW', 'zh-HK', 'zh-MO', 'zh-Hant', 'zh-Hant-TW', 'zh_HK']) expect(pickLang(l)).toBe('zh-TW');
    for (const l of ['ja', 'ja-JP', 'JA']) expect(pickLang(l)).toBe('ja');
    for (const l of ['ko', 'ko-KR']) expect(pickLang(l)).toBe('ko');
    for (const l of ['de', 'de-DE', 'de-AT']) expect(pickLang(l)).toBe('de');
    for (const l of ['es', 'es-ES', 'es-MX', 'es-419']) expect(pickLang(l)).toBe('es');
    for (const l of ['fr', 'fr-FR', 'fr-CA']) expect(pickLang(l)).toBe('fr');
    for (const l of ['en', 'en-US', 'it', '', undefined, null, 'zhx', 'jan', 'kor', 'dev', 'esp', 'fre']) {
      expect(pickLang(l)).toBe('en');
    }
  });

  it('translates and interpolates across languages', () => {
    expect(translate('zh-CN', 'save.saveFor', { host: 'github.com' })).toBe('保存 github.com 的登录信息？');
    expect(translate('zh-TW', 'save.saveFor', { host: 'github.com' })).toBe('儲存 github.com 的登入資訊？');
    expect(translate('ja', 'vault.all')).toBe('すべての項目');
    expect(translate('ko', 'vault.all')).toBe('모든 항목');
    expect(translate('de', 'vault.all')).toBe('Alle Einträge');
    expect(translate('es', 'vault.all')).toBe('Todos los elementos');
    expect(translate('fr', 'vault.all')).toBe('Tous les éléments');
    expect(translate('en', 'save.updateFor', { user: 'alice' })).toBe('Update password for alice?');
    expect(translate('zh-CN', 'toast.copied', { what: '密码' })).toBe('已复制密码');
  });

  it('leaves unknown placeholders alone and falls back safely to English, then to the key', () => {
    expect(translate('en', 'save.saveFor')).toBe('Save login for {host}?');
    expect(translate('en', 'save.saveFor', { other: 'x' })).toBe('Save login for {host}?');
    expect(translate('zh-CN', 'nonexistent' as never)).toBe('nonexistent');
    expect(translate('xx' as never, 'vault.all')).toBe('All items');
  });

  it('covers exactly the English keys with matching placeholders in all 8 locales', () => {
    const enKeys = translatedKeys('en') as MsgKey[];
    for (const l of SUPPORTED_LANGS) {
      const keys = translatedKeys(l);
      expect(keys.filter((k) => !enKeys.includes(k as MsgKey)), `${l} has extra keys`).toEqual([]);
      expect(enKeys.filter((k) => !keys.includes(k)), `${l} is missing keys`).toEqual([]);
      for (const k of enKeys) {
        const val = translate(l, k);
        expect(val.trim().length, `${l}.${k} should be non-empty`).toBeGreaterThan(0);
        expect(placeholders(val), `${l}.${k} placeholders mismatch`).toEqual(placeholders(translate('en', k)));
      }
    }
  });
});
