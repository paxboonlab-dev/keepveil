import { createContext, useCallback, useContext, useEffect, useMemo, useState, type ReactNode } from 'react';
import type { Language } from '../types';
import { en, type I18nKey } from './en';
import { zhCN } from './zh-CN';
import { zhTW } from './zh-TW';
import { ja } from './ja';
import { ko } from './ko';
import { de } from './de';
import { es } from './es';
import { fr } from './fr';

const dictionaries: Record<Language, Record<I18nKey, string>> = {
  en,
  'zh-CN': zhCN,
  'zh-TW': zhTW,
  ja,
  ko,
  de,
  es,
  fr,
};

export type { I18nKey };

export function detectLanguage(raw?: string): Language {
  const nav = raw ?? (typeof navigator !== 'undefined' ? navigator.language : 'en');
  const parts = nav.trim().replace(/_/g, '-').toLowerCase().split('-').filter(Boolean);
  const primary = parts[0] ?? '';
  switch (primary) {
    case 'zh':
      return parts.some((p) => p === 'tw' || p === 'hk' || p === 'mo' || p === 'hant') ? 'zh-TW' : 'zh-CN';
    case 'ja':
      return 'ja';
    case 'ko':
      return 'ko';
    case 'de':
      return 'de';
    case 'es':
      return 'es';
    case 'fr':
      return 'fr';
    default:
      return 'en';
  }
}

type Params = Record<string, string | number>;

export type TFn = (key: I18nKey, params?: Params) => string;

interface I18nContextValue {
  lang: Language;
  setLang: (l: Language) => void;
  t: TFn;
}

const I18nContext = createContext<I18nContextValue | null>(null);

function format(template: string, params?: Params): string {
  if (!params) return template;
  return template.replace(/\{(\w+)\}/g, (_, k: string) => (k in params ? String(params[k]) : `{${k}}`));
}

export function I18nProvider({ initial, children }: { initial?: Language; children: ReactNode }) {
  const [lang, setLangState] = useState<Language>(initial ?? detectLanguage());
  useEffect(() => {
    document.documentElement.lang = lang;
  }, [lang]);
  const setLang = useCallback((l: Language) => {
    setLangState(l);
  }, []);
  const t = useCallback<TFn>(
    (key, params) => {
      const dict = dictionaries[lang] ?? en;
      return format(dict[key] ?? en[key] ?? key, params);
    },
    [lang],
  );
  const value = useMemo(() => ({ lang, setLang, t }), [lang, setLang, t]);
  return <I18nContext.Provider value={value}>{children}</I18nContext.Provider>;
}

export function useI18n(): I18nContextValue {
  const ctx = useContext(I18nContext);
  if (!ctx) throw new Error('useI18n must be used inside I18nProvider');
  return ctx;
}

export function useT(): TFn {
  return useI18n().t;
}
