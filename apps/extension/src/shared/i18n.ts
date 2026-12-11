/**
 * Tiny i18n for the popup and the in-page UI. Language follows
 * `navigator.language` across 8 supported locales, falling back to English.
 * Missing keys fall back to English; unknown keys to the key itself.
 */
import { zhCN } from './locales/zh-CN';
import { zhTW } from './locales/zh-TW';
import { ja } from './locales/ja';
import { ko } from './locales/ko';
import { de } from './locales/de';
import { es } from './locales/es';
import { fr } from './locales/fr';

const en = {
  // popup: states
  'app.connecting': 'Connecting…',
  'app.notRunning': 'Keepveil is not running',
  'app.hostMissing': 'Native messaging host not found. Enable browser integration for this browser in the Keepveil app settings.',
  'app.keyMismatch': 'The app knows this browser with a different key. Re-pair from the options page.',
  'app.openApp': 'Open the Keepveil desktop app, then retry.',
  'app.retry': 'Retry',
  'app.notPaired': 'Not connected to Keepveil',
  'app.pairHint': 'Pair this browser with the Keepveil desktop app.',
  'app.pairRejected': 'The request was rejected. Try again and approve it in the app.',
  'app.connect': 'Connect to Keepveil',
  'app.approve': 'Approve in the Keepveil app',
  'app.approveHint': 'A confirmation dialog is waiting in the desktop app.',
  'app.locked': 'Vault is locked',
  'app.lockedNamed': '{name} is locked',
  'app.unlock': 'Unlock',
  'app.unlockInApp': 'Unlock in the Keepveil app',
  'app.pairingRejectedToast': 'Pairing was rejected in Keepveil',
  // popup: vault list
  'vault.search': 'Search vault',
  'vault.clearSearch': 'Clear search',
  'vault.new': 'New login',
  'vault.lock': 'Lock',
  'vault.settings': 'Settings',
  'vault.suggestions': 'Autofill suggestions',
  'vault.favorites': 'Favorites',
  'vault.all': 'All items',
  'vault.results': 'Results',
  'vault.notWeb': 'Autofill suggestions appear on web pages.',
  'vault.noMatch': 'No logins match this page.',
  'vault.loading': 'Loading…',
  'vault.empty': 'No items in this vault yet.',
  'vault.noResults': 'No items match “{q}”',
  'vault.fill': 'Fill',
  'vault.more': 'More options',
  'vault.copyUsername': 'Copy username',
  'vault.copyPassword': 'Copy password',
  'vault.copyTotp': 'Copy verification code',
  'vault.noUsername': 'No username',
  'vault.view': 'View item',
  'vault.searchNeedsNewerApp': 'Search needs a newer Keepveil app.',
  // popup: item view
  'item.back': 'Back',
  'item.username': 'Username',
  'item.password': 'Password',
  'item.totp': 'Verification code (TOTP)',
  'item.websites': 'Websites',
  'item.website': 'Website',
  'item.notes': 'Notes',
  'item.show': 'Show password',
  'item.hide': 'Hide password',
  'item.copy': 'Copy',
  'item.open': 'Open in new tab',
  'item.fill': 'Fill',
  'item.fillOn': 'Fill on {host}',
  'item.notForSite': 'This login is not saved for {host}.',
  'item.noFillTarget': 'Open a web page to fill this login.',
  'item.favorite': 'Favorite',
  // what was copied ("{what} copied")
  'what.username': 'Username',
  'what.password': 'Password',
  'what.totp': 'Verification code',
  'what.website': 'Website',
  // toasts
  'toast.copied': '{what} copied',
  'toast.copyFailed': 'Copy failed',
  'toast.noForm': 'No login form found on this page',
  'toast.noFormCodeCopied': 'No login form found · code copied',
  'toast.passwordCleared': 'Clipboard cleared',
  // inline menu
  'inline.showLogins': 'Keepveil: show logins',
  'inline.listLabel': 'Keepveil logins',
  'inline.noLogins': 'No logins for this site',
  'inline.unlock': 'Unlock Keepveil',
  'inline.lockedSub': 'Vault is locked',
  'inline.totpCopied': 'Verification code copied',
  // save card
  'save.saveFor': 'Save login for {host}?',
  'save.updateFor': 'Update password for {user}?',
  'save.save': 'Save',
  'save.update': 'Update',
  'save.notNow': 'Not now',
  'save.never': 'Never for this site',
  'save.close': 'Close',
  'save.noUsername': 'No username',
  'save.saved': 'Saved to Keepveil',
  'save.updated': 'Password updated',
  'save.errLocked': 'Keepveil is locked. Unlock it and try again.',
  'save.errNotPaired': 'This browser is not connected to Keepveil.',
  'save.errNotFound': 'That login no longer exists in Keepveil.',
  'save.errExpired': 'This offer has expired.',
  'save.errGeneric': 'Could not save to Keepveil.',
  'save.thisSite': 'this site',
  // passkey confirmation window
  'passkey.title': 'Sign in with a passkey',
  'passkey.choose': 'Choose a passkey saved in Keepveil',
  'passkey.lockedHint': 'Unlock Keepveil to use a passkey saved there, or use another device.',
  'passkey.none': 'No passkey for this site in Keepveil.',
  'passkey.otherDevice': 'Use another device or security key',
  'passkey.cancel': 'Cancel',
  'passkey.expired': 'This sign-in request has expired',
  'passkey.close': 'Close',
  'passkey.errSign': 'Keepveil could not sign in with this passkey.',
  'passkey.saveTitle': 'Save a passkey',
  'passkey.lockedSaveHint': 'Unlock Keepveil to save this passkey there, or use another device.',
  'passkey.account': 'Account',
  'passkey.saveTo': 'Save to',
  'passkey.newItem': 'New item',
  'passkey.save': 'Save passkey',
  'passkey.alreadySaved': 'A passkey for this account is already saved in Keepveil.',
  'passkey.ok': 'OK',
  'passkey.errSave': 'Keepveil could not save this passkey.',
  // popup editor
  'item.edit': 'Edit',
  'editor.newTitle': 'New login',
  'editor.editTitle': 'Edit login',
  'editor.title': 'Name',
  'editor.generate': 'Generate password',
  'editor.regenerate': 'Generate another',
  'editor.length': 'Length',
  'editor.totp': 'Verification code (TOTP)',
  'editor.totpSet': 'Set up',
  'editor.totpReplace': 'Replace',
  'editor.totpRemove': 'Remove',
  'editor.totpRemoved': 'Will be removed when you save',
  'editor.undo': 'Undo',
  'editor.addUrl': 'Add website',
  'editor.removeUrl': 'Remove website',
  'editor.keptHint': 'Folders, custom fields and passkeys are kept. Edit them in the Keepveil app.',
  'editor.cancel': 'Cancel',
  'editor.save': 'Save',
  'editor.trash': 'Move to trash',
  'editor.trashConfirm': 'Move to trash?',
  'editor.errTitle': 'Enter a name.',
  'editor.errTotp': 'Not a TOTP secret or otpauth:// link.',
  'toast.saved': 'Saved',
  'toast.trashed': 'Moved to trash',
} as const;

export type MsgKey = keyof typeof en;

export type Lang = 'en' | 'zh-CN' | 'zh-TW' | 'ja' | 'ko' | 'de' | 'es' | 'fr';

export const SUPPORTED_LANGS: readonly Lang[] = ['en', 'zh-CN', 'zh-TW', 'ja', 'ko', 'de', 'es', 'fr'];

const tables: Record<Lang, Record<MsgKey, string>> = {
  en,
  'zh-CN': zhCN,
  'zh-TW': zhTW,
  ja,
  ko,
  de,
  es,
  fr,
};

/** Keys that have a translation in `lang` (for tests / completeness checks). */
export function translatedKeys(l: Lang): string[] {
  return Object.keys(tables[l] ?? {});
}

export function pickLang(language: string | undefined | null): Lang {
  const parts = (language ?? '').trim().replace(/_/g, '-').toLowerCase().split('-').filter(Boolean);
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

export function translate(lang: Lang, key: MsgKey, params?: Record<string, string | number>): string {
  const table = tables[lang] ?? en;
  const raw = table[key] ?? en[key] ?? key;
  if (!params) return raw;
  return raw.replace(/\{(\w+)\}/g, (m, name: string) => (name in params ? String(params[name]) : m));
}

export const lang: Lang = pickLang(typeof navigator !== 'undefined' ? navigator.language : undefined);

export function t(key: MsgKey, params?: Record<string, string | number>): string {
  return translate(lang, key, params);
}
