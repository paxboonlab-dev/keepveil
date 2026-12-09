import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from 'react';
import { api, isTauri, onEvent } from '../api';
import { useVault } from './VaultContext';
import type { UpdateInfo } from '../types';
import { errorMessage } from '../types';

export const RELEASES_URL = 'https://github.com/paxboonlab-dev/keepveil/releases';

export type UpdateStatus =
  | 'idle'
  | 'checking'
  | 'up-to-date'
  | 'available'
  | 'downloading'
  | 'ready'
  | 'error';

export interface UpdaterProgressState {
  downloaded: number;
  total?: number;
}

interface UpdaterContextValue {
  currentVersion: string;
  status: UpdateStatus;
  update: UpdateInfo | null;
  progress: UpdaterProgressState | null;
  error: string | null;
  checkForUpdates: (opts?: { silent?: boolean }) => Promise<void>;
  installUpdate: () => Promise<void>;
  restartToApply: () => Promise<void>;
  openReleasesPage: () => Promise<void>;
}

const UpdaterContext = createContext<UpdaterContextValue | null>(null);

export function UpdaterProvider({ children }: { children: ReactNode }) {
  const { settings } = useVault();
  const [currentVersion, setCurrentVersion] = useState('0.1.1');
  const [status, setStatus] = useState<UpdateStatus>('idle');
  const [update, setUpdate] = useState<UpdateInfo | null>(null);
  const [progress, setProgress] = useState<UpdaterProgressState | null>(null);
  const [error, setError] = useState<string | null>(null);
  const autoCheckedRef = useRef(false);
  const busyRef = useRef(false);

  useEffect(() => {
    let cancelled = false;
    api
      .appVersion()
      .then((v) => {
        if (!cancelled && v) setCurrentVersion(v);
      })
      .catch(() => {
        /* fallback version stays 0.1.1 */
      });
    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => {
    return onEvent('update:progress', (p) => {
      if (p.event === 'started') {
        setProgress({ downloaded: 0, total: p.total });
      } else if (p.event === 'progress') {
        setProgress((prev) => ({ downloaded: p.downloaded, total: p.total ?? prev?.total }));
      } else if (p.event === 'finished') {
        setProgress((prev) => ({ downloaded: p.downloaded, total: p.total ?? prev?.total }));
      }
    });
  }, []);

  const checkForUpdates = useCallback(async (opts?: { silent?: boolean }) => {
    if (busyRef.current) return;
    busyRef.current = true;
    const silent = opts?.silent === true;
    if (!silent) {
      setError(null);
      setStatus('checking');
    }
    try {
      const info = await api.updateCheck();
      if (info) {
        setUpdate(info);
        setProgress(null);
        setError(null);
        setStatus('available');
      } else {
        setUpdate(null);
        setProgress(null);
        setStatus(silent ? 'idle' : 'up-to-date');
      }
    } catch (e) {
      if (silent) {
        setStatus('idle');
      } else {
        setError(errorMessage(e));
        setStatus('error');
      }
    } finally {
      busyRef.current = false;
    }
  }, []);

  // Run one quiet update check 5s after startup when enabled in settings.
  useEffect(() => {
    if (!isTauri || !settings || autoCheckedRef.current) return;
    if (settings.ui.autoCheckUpdates === false) {
      autoCheckedRef.current = true;
      return;
    }
    autoCheckedRef.current = true;
    const timer = window.setTimeout(() => {
      void checkForUpdates({ silent: true });
    }, 5000);
    return () => window.clearTimeout(timer);
  }, [settings, checkForUpdates]);

  const installUpdate = useCallback(async () => {
    if (busyRef.current || !update) return;
    busyRef.current = true;
    setError(null);
    setProgress({ downloaded: 0 });
    setStatus('downloading');
    try {
      await api.updateInstall();
      setStatus('ready');
    } catch (e) {
      setError(errorMessage(e));
      setStatus('error');
    } finally {
      busyRef.current = false;
    }
  }, [update]);

  const restartToApply = useCallback(async () => {
    try {
      await api.appRestart();
    } catch (e) {
      setError(errorMessage(e));
      setStatus('error');
    }
  }, []);

  const openReleasesPage = useCallback(async () => {
    if (isTauri) {
      const { openUrl } = await import('@tauri-apps/plugin-opener');
      await openUrl(RELEASES_URL);
      return;
    }
    window.open(RELEASES_URL, '_blank', 'noopener,noreferrer');
  }, []);

  const value = useMemo<UpdaterContextValue>(
    () => ({
      currentVersion,
      status,
      update,
      progress,
      error,
      checkForUpdates,
      installUpdate,
      restartToApply,
      openReleasesPage,
    }),
    [currentVersion, status, update, progress, error, checkForUpdates, installUpdate, restartToApply, openReleasesPage],
  );

  return <UpdaterContext.Provider value={value}>{children}</UpdaterContext.Provider>;
}

export function useUpdater(): UpdaterContextValue {
  const ctx = useContext(UpdaterContext);
  if (!ctx) throw new Error('useUpdater must be used inside UpdaterProvider');
  return ctx;
}
