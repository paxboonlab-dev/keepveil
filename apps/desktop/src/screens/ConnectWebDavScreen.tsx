import { ArrowLeft } from 'lucide-react';
import { useState, type FormEvent } from 'react';
import { api } from '../api';
import { Button, ErrorText, FieldLabel, Input, PasswordInput } from '../components/ui';
import { useVault } from '../hooks/VaultContext';
import { useT } from '../i18n';
import { cx } from '../lib/utils';
import { errorMessage } from '../types';
import { AuthShell, VaultLogo } from './AuthShell';

interface ConnectWebDavScreenProps {
  onBack: () => void;
  onConnected: () => void;
}

const JIANGUOYUN_URL = 'https://dav.jianguoyun.com/dav/';

export function ConnectWebDavScreen({ onBack, onConnected }: ConnectWebDavScreenProps) {
  const t = useT();
  const { settings, saveSettings, refreshStatus } = useVault();
  const existing = settings?.vault.webdav;
  const [webdav, setWebdav] = useState({
    url: existing?.url ?? '',
    username: existing?.username ?? '',
    remotePath: existing?.remotePath || '/Keepveil/Keepveil.kdbx',
  });
  const [webdavPw, setWebdavPw] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [testing, setTesting] = useState(false);
  const [testResult, setTestResult] = useState<{ ok: boolean; message: string } | null>(null);

  const webdavReady = !!webdav.url.trim() && !!webdav.username.trim() && !!webdavPw && !!webdav.remotePath.trim();

  const testWebdav = async () => {
    setTesting(true);
    setTestResult(null);
    try {
      setTestResult(await api.webdavTest({ url: webdav.url.trim(), username: webdav.username.trim(), password: webdavPw }));
    } catch (err) {
      setTestResult({ ok: false, message: errorMessage(err) });
    } finally {
      setTesting(false);
    }
  };

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (!webdavReady || busy) return;
    setBusy(true);
    setError('');
    try {
      if (settings) {
        await saveSettings({
          ...settings,
          vault: {
            ...settings.vault,
            mode: 'webdav',
            webdav: {
              url: webdav.url.trim(),
              username: webdav.username.trim(),
              remotePath: webdav.remotePath.trim(),
            },
          },
        });
      }
      await api.webdavSetPassword(webdavPw);
      await refreshStatus();
      onConnected();
    } catch (err) {
      setError(errorMessage(err));
      setBusy(false);
    }
  };

  return (
    <AuthShell
      width="max-w-[460px]"
      header={
        <>
          <VaultLogo size={48} />
          <h1 className="mt-3 text-[20px] font-semibold">{t('webdavConnect.title')}</h1>
          <p className="mt-1 text-[12px] leading-relaxed text-muted">{t('webdavConnect.subtitle')}</p>
        </>
      }
      toolbar={
        <Button variant="subtle" size="sm" pill icon={<ArrowLeft size={13} />} onClick={onBack} className="pl-2">
          {t('common.back')}
        </Button>
      }
    >
      <form onSubmit={submit} className="space-y-4">
        <div>
          <FieldLabel>{t('vault.webdav.url')}</FieldLabel>
          <div className="flex gap-2">
            <Input
              className="flex-1"
              value={webdav.url}
              onChange={(e) => setWebdav({ ...webdav, url: e.target.value })}
              placeholder="https://dav.jianguoyun.com/dav/"
              spellCheck={false}
              autoFocus
            />
            <Button onClick={() => setWebdav({ ...webdav, url: JIANGUOYUN_URL })}>{t('vault.webdav.preset.jianguoyun')}</Button>
          </div>
        </div>

        <div className="grid grid-cols-2 gap-3">
          <div>
            <FieldLabel>{t('vault.webdav.username')}</FieldLabel>
            <Input
              value={webdav.username}
              onChange={(e) => setWebdav({ ...webdav, username: e.target.value })}
              spellCheck={false}
              autoComplete="off"
            />
          </div>
          <div>
            <FieldLabel>{t('create.webdav.appPassword')}</FieldLabel>
            <PasswordInput value={webdavPw} onChange={(e) => setWebdavPw(e.target.value)} autoComplete="off" />
          </div>
        </div>
        <p className="-mt-2 text-[11px] text-faint">{t('vault.webdav.passwordHint')}</p>

        <div>
          <FieldLabel>{t('vault.webdav.remotePath')}</FieldLabel>
          <Input
            value={webdav.remotePath}
            onChange={(e) => setWebdav({ ...webdav, remotePath: e.target.value })}
            spellCheck={false}
          />
        </div>

        <div className="flex items-center gap-2">
          <Button onClick={testWebdav} loading={testing} disabled={!webdav.url.trim() || !webdav.username.trim() || !webdavPw}>
            {testing ? t('vault.webdav.testing') : t('vault.webdav.test')}
          </Button>
          {testResult && <span className={cx('text-xs', testResult.ok ? 'text-success' : 'text-danger')}>{testResult.message}</span>}
        </div>

        <ErrorText>{error}</ErrorText>
        <Button type="submit" variant="primary" className="h-9 w-full" disabled={!webdavReady || busy} loading={busy}>
          {busy ? t('webdavConnect.connecting') : !webdavReady ? t('create.webdav.incomplete') : t('webdavConnect.button')}
        </Button>
      </form>
    </AuthShell>
  );
}
