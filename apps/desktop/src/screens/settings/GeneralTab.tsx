import { useI18n } from '../../i18n';
import { Button, Select, Toggle } from '../../components/ui';
import { resetSiteIcons } from '../../components/SiteIcon';
import { useUpdater } from '../../hooks/UpdaterContext';
import { useVault } from '../../hooks/VaultContext';
import { useToast } from '../../hooks/useToast';
import type { Language, Settings, ThemeSetting } from '../../types';
import { errorMessage } from '../../types';
import { SettingsRow, SettingsSection } from './SettingsModal';

export function GeneralTab() {
  const { t, setLang } = useI18n();
  const { settings, saveSettings } = useVault();
  const updater = useUpdater();
  const toast = useToast();
  if (!settings) return null;

  const update = async (patch: (s: Settings) => Settings) => {
    try {
      await saveSettings(patch(settings));
    } catch (e) {
      toast(errorMessage(e), 'error');
    }
  };

  const pct =
    updater.progress?.total && updater.progress.total > 0
      ? Math.min(100, Math.round((updater.progress.downloaded / updater.progress.total) * 100))
      : null;

  const versionHint =
    updater.status === 'checking'
      ? t('general.update.checking')
      : updater.status === 'up-to-date'
        ? t('general.update.upToDate')
        : updater.status === 'available' && updater.update
          ? t('general.update.available', { version: updater.update.version })
          : updater.status === 'downloading'
            ? pct !== null
              ? t('general.update.downloadingPct', { pct })
              : t('general.update.downloading')
            : updater.status === 'ready' && updater.update
              ? t('general.update.ready', { version: updater.update.version })
              : updater.status === 'error'
                ? t('general.update.error')
                : undefined;

  return (
    <>
      <SettingsSection title={t('general.section.display')}>
        <SettingsRow label={t('general.theme')}>
          <Select
            value={settings.ui.theme}
            onChange={(e) => update((s) => ({ ...s, ui: { ...s.ui, theme: e.target.value as ThemeSetting } }))}
          >
            <option value="system">{t('general.theme.system')}</option>
            <option value="light">{t('general.theme.light')}</option>
            <option value="dark">{t('general.theme.dark')}</option>
          </Select>
        </SettingsRow>
        <SettingsRow label={t('general.language')}>
          <Select
            value={settings.ui.language}
            onChange={(e) => {
              const language = e.target.value as Language;
              setLang(language);
              update((s) => ({ ...s, ui: { ...s.ui, language } }));
            }}
          >
            <option value="en">English</option>
            <option value="zh-CN">简体中文</option>
            <option value="zh-TW">繁體中文</option>
            <option value="ja">日本語</option>
            <option value="ko">한국어</option>
            <option value="de">Deutsch</option>
            <option value="es">Español</option>
            <option value="fr">Français</option>
          </Select>
        </SettingsRow>
        <Toggle
          label={t('general.siteIcons')}
          description={t('general.siteIconsDesc')}
          checked={settings.ui.siteIcons !== false}
          onChange={(v) => {
            resetSiteIcons();
            update((s) => ({ ...s, ui: { ...s.ui, siteIcons: v } }));
          }}
        />
      </SettingsSection>

      <SettingsSection title={t('general.section.locking')}>
        <SettingsRow label={t('general.autoLock')}>
          <Select
            value={settings.security.autoLockMinutes}
            onChange={(e) => update((s) => ({ ...s, security: { ...s.security, autoLockMinutes: Number(e.target.value) } }))}
          >
            {[1, 5, 15, 30, 60, 240].map((n) => (
              <option key={n} value={n}>
                {t('general.minutes', { n })}
              </option>
            ))}
            <option value={0}>{t('general.autoLockNever')}</option>
          </Select>
        </SettingsRow>
        <SettingsRow label={t('general.clearClipboard')}>
          <Select
            value={settings.security.clearClipboardSeconds}
            onChange={(e) => update((s) => ({ ...s, security: { ...s.security, clearClipboardSeconds: Number(e.target.value) } }))}
          >
            {[10, 20, 30, 60, 120].map((n) => (
              <option key={n} value={n}>
                {t('general.seconds', { n })}
              </option>
            ))}
            <option value={0}>{t('general.clearClipboardNever')}</option>
          </Select>
        </SettingsRow>
        <Toggle
          label={t('general.lockOnSleep')}
          checked={settings.security.lockOnSleep}
          onChange={(v) => update((s) => ({ ...s, security: { ...s.security, lockOnSleep: v } }))}
        />
      </SettingsSection>

      <SettingsSection title={t('general.section.updates')}>
        <Toggle
          label={t('general.autoCheckUpdates')}
          description={t('general.autoCheckUpdatesDesc')}
          checked={settings.ui.autoCheckUpdates !== false}
          onChange={(v) => update((s) => ({ ...s, ui: { ...s.ui, autoCheckUpdates: v } }))}
        />
        <SettingsRow label={t('general.version', { version: updater.currentVersion })} hint={versionHint}>
          <div className="flex justify-end">
            {updater.status === 'ready' ? (
              <Button variant="primary" size="sm" onClick={() => void updater.restartToApply()}>
                {t('general.update.restartNow')}
              </Button>
            ) : updater.status === 'available' || updater.status === 'downloading' ? (
              <Button
                variant="primary"
                size="sm"
                loading={updater.status === 'downloading'}
                onClick={() => void updater.installUpdate()}
              >
                {updater.status === 'downloading'
                  ? pct !== null
                    ? t('general.update.downloadingPct', { pct })
                    : t('general.update.downloading')
                  : t('general.update.downloadAndInstall')}
              </Button>
            ) : (
              <Button
                variant="secondary"
                size="sm"
                loading={updater.status === 'checking'}
                onClick={() => void updater.checkForUpdates()}
              >
                {updater.status === 'checking' ? t('general.update.checking') : t('general.update.check')}
              </Button>
            )}
          </div>
        </SettingsRow>
        {updater.update &&
          (updater.status === 'available' || updater.status === 'downloading' || updater.status === 'ready') && (
            <div className="mt-2 rounded-lg bg-surface-2 p-3 text-xs">
              <div className="flex items-center justify-between gap-2">
                <span className="font-medium text-text">
                  {t('general.update.available', { version: updater.update.version })}
                </span>
                <button
                  type="button"
                  onClick={() => void updater.openReleasesPage()}
                  className="text-accent hover:underline"
                >
                  {t('general.update.viewRelease')}
                </button>
              </div>
              {updater.status === 'downloading' && (
                <div className="mt-2 h-1.5 w-full overflow-hidden rounded-full bg-surface-3">
                  <div
                    className="h-full rounded-full bg-accent transition-[width] duration-150"
                    style={{ width: `${pct ?? 35}%` }}
                  />
                </div>
              )}
              {updater.update.body && (
                <p className="mt-2 whitespace-pre-wrap leading-relaxed text-muted">{updater.update.body}</p>
              )}
            </div>
          )}
        {updater.status === 'error' && updater.error && (
          <div className="mt-2 rounded-lg bg-danger-soft px-3 py-2 text-xs text-danger">
            <div>{updater.error}</div>
            <button
              type="button"
              onClick={() => void updater.openReleasesPage()}
              className="mt-1 font-medium underline"
            >
              {t('general.update.viewRelease')}
            </button>
          </div>
        )}
      </SettingsSection>
    </>
  );
}
