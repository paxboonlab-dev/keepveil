import { Bot, Fingerprint, FolderOpen, Import, Loader2, Plus, Server } from 'lucide-react';
import { useCallback, useEffect, useRef, useState, type FormEvent } from 'react';
import { api, isTauri, onEvent } from '../api';
import { useT } from '../i18n';
import { useVault } from '../hooks/VaultContext';
import { consumeSuppressAutoBiometric } from '../lib/biometric';
import { pickFile } from '../lib/platform';
import { errorMessage, type BiometricStatus, type UnlockWaitPrompt } from '../types';
import { Button, ErrorText, FieldLabel, PasswordInput } from '../components/ui';
import { AuthSettingsActions, AuthShell, VaultLogo } from './AuthShell';
import { baseName, cx, friendlyLocation } from '../lib/utils';

interface UnlockScreenProps {
  onCreate: (thenImport: boolean) => void;
  onConnectWebDav: () => void;
  onOpenSettings: () => void;
}

export function UnlockScreen({ onCreate, onConnectWebDav, onOpenSettings }: UnlockScreenProps) {
  const t = useT();
  const { status, settings, refreshStatus, saveSettings } = useVault();
  const [password, setPassword] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [waitingAgent, setWaitingAgent] = useState<UnlockWaitPrompt | null>(null);
  const [biometric, setBiometric] = useState<BiometricStatus | null>(null);
  const [bioBusy, setBioBusy] = useState(false);
  const [bioNotice, setBioNotice] = useState('');
  const [ctaMotionReady, setCtaMotionReady] = useState(false);
  const [shaking, setShaking] = useState(false);
  const biometricRef = useRef<BiometricStatus | null>(null);
  const passwordRef = useRef<HTMLInputElement>(null);
  const shakeTimerRef = useRef<number | null>(null);
  const bioInFlightRef = useRef(false);
  const lastBioEndRef = useRef(0);
  const suppressedUntilBlurRef = useRef(false);

  const name = status?.name ?? (status?.path ? baseName(status.path).replace(/\.kdbx$/i, '') : t('app.name'));
  const nameRef = useRef(name);
  nameRef.current = name;
  const vaultKey = `${status?.mode ?? ''}:${status?.path ?? ''}`;
  const useBiometricCta = Boolean(biometric?.enabled) && password.length === 0;
  const showUseBiometricInstead = Boolean(biometric?.enabled) && password.length > 0;

  useEffect(() => {
    if (biometric === null || ctaMotionReady) return;
    const raf = requestAnimationFrame(() => setCtaMotionReady(true));
    return () => cancelAnimationFrame(raf);
  }, [biometric, ctaMotionReady]);

  useEffect(() => {
    return () => {
      if (shakeTimerRef.current !== null) window.clearTimeout(shakeTimerRef.current);
    };
  }, []);

  const refreshBiometric = useCallback(async () => {
    try {
      const bio = await api.biometricStatus();
      biometricRef.current = bio;
      setBiometric(bio);
      if (bio.invalidated) {
        setBioNotice(t('unlock.biometricInvalidated', { name: bio.biometryName ?? 'Touch ID' }));
      }
      return bio;
    } catch {
      biometricRef.current = null;
      setBiometric(null);
      return null;
    }
  }, [t]);

  const unlockWithBiometric = useCallback(async () => {
    if (bioInFlightRef.current) return;
    bioInFlightRef.current = true;
    setBioBusy(true);
    setError('');
    try {
      const biometryName = biometricRef.current?.biometryName ?? 'Touch ID';
      const res = await api.vaultUnlockBiometric(t('unlock.biometricReason', { name: nameRef.current }));
      if (res.outcome === 'unlocked') {
        await refreshStatus();
      } else if (res.outcome === 'cancelled') {
        suppressedUntilBlurRef.current = true;
        passwordRef.current?.focus();
      } else if (res.outcome === 'invalidated') {
        setBioNotice(t('unlock.biometricInvalidated', { name: biometryName }));
        await refreshBiometric();
      } else if (res.outcome === 'wrong-password') {
        setBioNotice(t('unlock.biometricPasswordChanged', { name: biometryName }));
        await refreshBiometric();
      }
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      lastBioEndRef.current = Date.now();
      bioInFlightRef.current = false;
      setBioBusy(false);
    }
  }, [refreshBiometric, refreshStatus, t]);

  const maybeAutoBiometric = useCallback(() => {
    if (!biometricRef.current?.enabled) return;
    if (bioInFlightRef.current) return;
    if (suppressedUntilBlurRef.current) return;
    if (Date.now() - lastBioEndRef.current < 800) return;
    if (!document.hasFocus()) return;
    void unlockWithBiometric();
  }, [unlockWithBiometric]);

  useEffect(() => {
    let active = true;
    suppressedUntilBlurRef.current = consumeSuppressAutoBiometric();
    (async () => {
      const bio = await refreshBiometric();
      if (!active || !bio?.enabled) return;
      maybeAutoBiometric();
    })();
    return () => {
      active = false;
    };
  }, [vaultKey, refreshBiometric, maybeAutoBiometric]);

  useEffect(() => {
    const onBlur = () => {
      if (!bioInFlightRef.current && Date.now() - lastBioEndRef.current > 800) {
        suppressedUntilBlurRef.current = false;
      }
    };
    const onFocus = () => {
      maybeAutoBiometric();
    };
    window.addEventListener('blur', onBlur);
    window.addEventListener('focus', onFocus);
    return () => {
      window.removeEventListener('blur', onBlur);
      window.removeEventListener('focus', onFocus);
    };
  }, [maybeAutoBiometric]);

  useEffect(() => {
    api.agentPendingUnlock().then(setWaitingAgent).catch(() => {});
    const offReq = onEvent('agent:unlock-requested', (p) => {
      setWaitingAgent(p);
      suppressedUntilBlurRef.current = false;
      if (biometricRef.current?.enabled) void unlockWithBiometric();
    });
    const offClr = onEvent('agent:unlock-cleared', () => setWaitingAgent(null));
    return () => {
      offReq();
      offClr();
    };
  }, [unlockWithBiometric]);

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (!password) {
      if (biometricRef.current?.enabled && !bioBusy) {
        void unlockWithBiometric();
      }
      return;
    }
    setBusy(true);
    setError('');
    try {
      await api.vaultUnlock({ password });
      await refreshStatus();
    } catch (err) {
      const msg = errorMessage(err);
      setError(/credential|password/i.test(msg) ? t('unlock.wrongPassword') : msg);
      setPassword('');
      setShaking(false);
      if (shakeTimerRef.current !== null) window.clearTimeout(shakeTimerRef.current);
      requestAnimationFrame(() => {
        setShaking(true);
        shakeTimerRef.current = window.setTimeout(() => setShaking(false), 300);
      });
    } finally {
      setBusy(false);
    }
  };

  const openOther = async () => {
    const path = await pickFile({ title: t('unlock.openOther'), filters: [{ name: 'KeePass', extensions: ['kdbx'] }] });
    if (!path || !settings) return;
    try {
      await saveSettings({ ...settings, vault: { ...settings.vault, mode: 'folder', path } });
      await refreshStatus();
      setError('');
      setBioNotice('');
    } catch (err) {
      setError(errorMessage(err));
    }
  };

  return (
    <AuthShell
      header={
        <>
          <VaultLogo size={56} />
          <h1 className="mt-4 text-[20px] font-semibold">{name}</h1>
          {status?.path && (
            <p className="mt-1 max-w-[340px] truncate text-[12px] text-muted" title={status.path}>
              {(() => {
                const loc = friendlyLocation(status.path);
                return (
                  <>
                    {loc.place}
                    <span className="mx-1 text-faint">›</span>
                    {loc.file}
                  </>
                );
              })()}
            </p>
          )}
        </>
      }
      toolbarRight={<AuthSettingsActions onOpenSettings={onOpenSettings} />}
      footer={
        <div className="flex flex-col items-center gap-0.5">
          <LinkButton icon={<FolderOpen size={14} />} onClick={openOther}>
            {t('unlock.openOther')}
          </LinkButton>
          <LinkButton icon={<Server size={14} />} onClick={onConnectWebDav}>
            {t('unlock.connectWebdav')}
          </LinkButton>
          <LinkButton icon={<Plus size={14} />} onClick={() => onCreate(false)}>
            {t('unlock.createNew')}
          </LinkButton>
          <LinkButton icon={<Import size={14} />} onClick={() => onCreate(true)}>
            {t('unlock.importBitwarden')}
          </LinkButton>
        </div>
      }
    >
      <form onSubmit={submit}>
        {waitingAgent && (
          <div className="mb-4 flex items-start justify-between gap-2.5 rounded-xl bg-accent-soft px-3.5 py-2.5 text-xs">
            <div className="flex min-w-0 items-start gap-2">
              <Bot size={15} className="mt-0.5 shrink-0 text-accent" />
              <div className="min-w-0">
                <div className="font-medium text-text">
                  {t('unlock.agentWaiting', { client: waitingAgent.clientName })}
                </div>
                {waitingAgent.reason && <div className="mt-0.5 truncate text-[11px] text-muted">{waitingAgent.reason}</div>}
              </div>
            </div>
            <button
              type="button"
              onClick={() => api.agentUnlockWaitCancel().catch(() => {})}
              className="shrink-0 text-[11px] font-medium text-accent hover:underline"
            >
              {t('common.cancel')}
            </button>
          </div>
        )}
        {bioNotice && (
          <div className="mb-4 rounded-xl bg-warning-soft px-3.5 py-2.5 text-xs leading-relaxed text-warning">
            {bioNotice}
          </div>
        )}
        <FieldLabel htmlFor="master">{t('unlock.masterPassword')}</FieldLabel>
        <div className={cx(shaking && 'animate-shake')}>
          <PasswordInput
            ref={passwordRef}
            id="master"
            value={password}
            onChange={(e) => setPassword(e.target.value)}
            autoFocus
            disabled={busy || bioBusy}
            autoComplete="current-password"
            className="[&>input]:h-9"
          />
        </div>
        <ErrorText>{error}</ErrorText>
        {biometric?.enabled ? (
          <Button
            type="submit"
            variant="primary"
            className="relative mt-4 h-9 w-full overflow-hidden"
            aria-busy={busy || bioBusy}
            disabled={useBiometricCta ? busy || bioBusy : !password || busy || bioBusy}
          >
            <span className="relative flex h-full w-full items-center justify-center">
              <span
                aria-hidden={!useBiometricCta}
                className={cx(
                  'unlock-cta-layer absolute inset-0 inline-flex items-center justify-center gap-1.5',
                  ctaMotionReady && 'transition-[opacity,transform] duration-[180ms] ease-[cubic-bezier(0.2,0,0,1)]',
                  useBiometricCta
                    ? 'translate-y-0 scale-100 opacity-100'
                    : 'pointer-events-none -translate-y-1.5 scale-[0.98] opacity-0',
                )}
              >
                {bioBusy ? <Loader2 size={14} className="animate-spin-slow" /> : <Fingerprint size={15} />}
                <span>{t('unlock.biometricButton', { name: biometric.biometryName ?? 'Touch ID' })}</span>
              </span>
              <span
                aria-hidden={useBiometricCta}
                className={cx(
                  'unlock-cta-layer absolute inset-0 inline-flex items-center justify-center gap-1.5',
                  ctaMotionReady && 'transition-[opacity,transform] duration-[180ms] ease-[cubic-bezier(0.2,0,0,1)]',
                  !useBiometricCta
                    ? 'translate-y-0 scale-100 opacity-100'
                    : 'pointer-events-none translate-y-1.5 scale-[0.98] opacity-0',
                )}
              >
                {busy && <Loader2 size={14} className="animate-spin-slow" />}
                <span>{busy ? t('unlock.unlocking') : t('unlock.button')}</span>
              </span>
            </span>
          </Button>
        ) : (
          <Button type="submit" variant="primary" className="mt-4 h-9 w-full" loading={busy} disabled={!password || bioBusy}>
            {busy ? t('unlock.unlocking') : t('unlock.button')}
          </Button>
        )}
        {biometric?.enabled && (
          <div
            aria-hidden={!showUseBiometricInstead}
            className={cx(
              'unlock-reveal grid',
              ctaMotionReady && 'transition-[grid-template-rows,opacity,margin] duration-200 ease-[cubic-bezier(0.2,0,0,1)]',
              showUseBiometricInstead
                ? '-mb-2.5 grid-rows-[1fr] opacity-100'
                : 'pointer-events-none mb-0 grid-rows-[0fr] opacity-0',
            )}
          >
            <div className="overflow-hidden">
              <div
                className={cx(
                  'unlock-reveal flex justify-center pt-1.5',
                  ctaMotionReady && 'transition-transform duration-200 ease-[cubic-bezier(0.2,0,0,1)]',
                  showUseBiometricInstead ? 'translate-y-0' : '-translate-y-1',
                )}
              >
                <button
                  type="button"
                  tabIndex={showUseBiometricInstead ? 0 : -1}
                  disabled={busy || bioBusy}
                  onClick={() => {
                    setPassword('');
                    void unlockWithBiometric();
                  }}
                  className="tr inline-flex items-center gap-1 rounded-md px-2 py-0.5 text-[12px] leading-5 text-muted hover:bg-hover hover:text-text focus:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-45"
                >
                  <Fingerprint size={13} />
                  {t('unlock.useBiometricInstead', { name: biometric.biometryName ?? 'Touch ID' })}
                </button>
              </div>
            </div>
          </div>
        )}
        {!isTauri && <p className="mt-3 text-center text-[11px] text-faint">{t('unlock.hintMock')}</p>}
      </form>
    </AuthShell>
  );
}

export function LinkButton({ icon, children, onClick }: { icon?: React.ReactNode; children: React.ReactNode; onClick: () => void }) {
  return (
    <button
      type="button"
      onClick={onClick}
      className="tr inline-flex h-8 items-center gap-2 rounded-lg px-2.5 text-left text-[12.5px] text-muted hover:bg-hover hover:text-text focus:outline-none focus-visible:ring-2 focus-visible:ring-ring"
    >
      <span className="text-faint">{icon}</span>
      {children}
    </button>
  );
}
