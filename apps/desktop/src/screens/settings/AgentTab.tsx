import { Bot, Check, Copy, ShieldAlert, ShieldCheck, Sparkles, Trash2, X } from 'lucide-react';
import { useCallback, useEffect, useState } from 'react';
import { api, onEvent } from '../../api';
import { Button, Input, StatusPill, Toggle } from '../../components/ui';
import { useCopy } from '../../hooks/useCopy';
import { useVault } from '../../hooks/VaultContext';
import { useToast } from '../../hooks/useToast';
import { useI18n } from '../../i18n';
import { formatDateTime } from '../../lib/utils';
import type {
  AgentAuditEvent,
  AgentClientApplyResult,
  AgentClientIntegration,
  AgentClientKey,
  AgentLeaseInfo,
  AgentStatus,
} from '../../types';
import { errorMessage } from '../../types';
import { SettingsRow, SettingsSection } from './SettingsModal';

const AI_CLIENTS: AgentClientKey[] = [
  'claudeCode',
  'claudeDesktop',
  'cursor',
  'windsurf',
  'codex',
  'antigravity',
];

const DEFAULT_CLIENTS: AgentClientIntegration = {
  claudeCode: false,
  claudeDesktop: false,
  cursor: false,
  windsurf: false,
  codex: false,
  antigravity: false,
};

export function AgentTab() {
  const { t, lang } = useI18n();
  const { settings, saveSettings } = useVault();
  const toast = useToast();
  const copy = useCopy();

  const [status, setStatus] = useState<AgentStatus | null>(null);
  const [leases, setLeases] = useState<AgentLeaseInfo[]>([]);
  const [audit, setAudit] = useState<AgentAuditEvent[]>([]);
  const [portInput, setPortInput] = useState('17443');
  const [saving, setSaving] = useState(false);
  const [applyingClients, setApplyingClients] = useState(false);
  const [clientResults, setClientResults] = useState<AgentClientApplyResult[] | null>(null);
  const [cliPath, setCliPath] = useState<string | null>(null);
  const [installingSkill, setInstallingSkill] = useState(false);
  const [skillInstalledPath, setSkillInstalledPath] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    try {
      const [st, ls, au, cp] = await Promise.all([
        api.agentStatus(),
        api.agentLeasesList(),
        api.agentAuditList(),
        api.agentCliPath(),
      ]);
      setStatus(st);
      setLeases(ls);
      setAudit(au);
      setPortInput(String(st.proxyPort));
      setCliPath(cp);
    } catch {
      /* ignore when unavailable */
    }
  }, []);

  useEffect(() => {
    refresh();
    return onEvent('agent:changed', () => {
      refresh();
    });
  }, [refresh]);

  if (!settings) return null;

  const agentCfg = settings.agent ?? { enabled: true, proxyPort: 17443, clients: DEFAULT_CLIENTS };
  const clientsCfg = agentCfg.clients ?? DEFAULT_CLIENTS;

  const toggleEnabled = async (enabled: boolean) => {
    setSaving(true);
    try {
      await saveSettings({ ...settings, agent: { ...agentCfg, enabled } });
      await refresh();
    } catch (e) {
      toast(errorMessage(e), 'error');
    } finally {
      setSaving(false);
    }
  };

  const applyPort = async () => {
    const port = Number.parseInt(portInput, 10);
    if (!Number.isInteger(port) || port < 1024 || port > 65535) {
      toast(t('agent.invalidPort'), 'error');
      return;
    }
    setSaving(true);
    try {
      await saveSettings({ ...settings, agent: { ...agentCfg, proxyPort: port } });
      await refresh();
      toast(t('settings.saved'), 'success');
    } catch (e) {
      toast(errorMessage(e), 'error');
    } finally {
      setSaving(false);
    }
  };

  const toggleClient = async (key: AgentClientKey, v: boolean) => {
    try {
      await saveSettings({
        ...settings,
        agent: { ...agentCfg, clients: { ...clientsCfg, [key]: v } },
      });
    } catch (e) {
      toast(errorMessage(e), 'error');
    }
  };

  const applyClients = async () => {
    setApplyingClients(true);
    try {
      setClientResults(await api.agentClientsApply());
    } catch (e) {
      toast(errorMessage(e), 'error');
    } finally {
      setApplyingClients(false);
    }
  };

  const installSkill = async () => {
    setInstallingSkill(true);
    try {
      const res = await api.agentSkillInstall();
      setSkillInstalledPath(res.path);
      toast(t('agent.skillInstalled'), 'success');
    } catch (e) {
      toast(errorMessage(e), 'error');
    } finally {
      setInstallingSkill(false);
    }
  };

  const copySkill = async () => {
    try {
      const txt = await api.agentSkillContent();
      copy(txt, t('agent.skillSection'));
    } catch (e) {
      toast(errorMessage(e), 'error');
    }
  };

  const revoke = async (id: string) => {
    try {
      await api.agentLeaseRevoke(id);
      await refresh();
    } catch (e) {
      toast(errorMessage(e), 'error');
    }
  };

  const revokeAll = async () => {
    try {
      await api.agentLeasesRevokeAll();
      await refresh();
    } catch (e) {
      toast(errorMessage(e), 'error');
    }
  };

  const clearAudit = async () => {
    try {
      await api.agentAuditClear();
      await refresh();
    } catch (e) {
      toast(errorMessage(e), 'error');
    }
  };

  const mcpSnippet = JSON.stringify(
    {
      mcpServers: {
        keepveil: {
          command: cliPath || 'keepveil-cli',
          args: ['mcp'],
        },
      },
    },
    null,
    2,
  );

  return (
    <>
      <SettingsSection title={t('agent.proxySection')} description={t('agent.intro')}>
        <SettingsRow label={t('agent.status')}>
          <div className="flex justify-end">
            {status?.running ? (
              <StatusPill tone="success" icon={<ShieldCheck size={12} />}>
                <span className="font-mono text-[11px]">{status.proxyBaseUrl}</span>
              </StatusPill>
            ) : (
              <StatusPill tone="neutral" icon={<ShieldAlert size={12} />}>
                {t('agent.stopped')}
              </StatusPill>
            )}
          </div>
        </SettingsRow>
        <Toggle
          label={t('agent.enabled')}
          description={t('agent.enabledHint')}
          checked={agentCfg.enabled}
          disabled={saving}
          onChange={toggleEnabled}
        />
        <SettingsRow label={t('agent.port')}>
          <div className="flex items-center gap-1.5">
            <Input
              value={portInput}
              onChange={(e) => setPortInput(e.target.value)}
              className="font-mono text-xs"
              inputMode="numeric"
            />
            <Button size="sm" variant="primary" onClick={applyPort} loading={saving}>
              {t('common.apply')}
            </Button>
          </div>
        </SettingsRow>
      </SettingsSection>

      <SettingsSection title={t('agent.clientsSection')} description={t('agent.clientsIntro')}>
        {AI_CLIENTS.map((c) => (
          <Toggle
            key={c}
            label={t(`agent.client.${c}` as const)}
            checked={clientsCfg[c]}
            onChange={(v) => toggleClient(c, v)}
          />
        ))}
        <div className="flex items-center gap-3 pt-4">
          <Button variant="primary" onClick={applyClients} loading={applyingClients}>
            {applyingClients ? t('agent.clientsApplying') : t('agent.clientsApply')}
          </Button>
        </div>
      </SettingsSection>

      {clientResults && (
        <SettingsSection title={t('browser.results')}>
          {clientResults.map((r) => (
            <div key={r.client} className="flex min-h-[36px] items-center gap-2.5 py-1.5 text-xs">
              <span
                className={
                  r.ok
                    ? 'flex h-5 w-5 items-center justify-center rounded-full bg-success-soft text-success'
                    : 'flex h-5 w-5 items-center justify-center rounded-full bg-danger-soft text-danger'
                }
              >
                {r.ok ? <Check size={12} /> : <X size={12} />}
              </span>
              <span className="w-28 font-medium">{t(`agent.client.${r.client as AgentClientKey}` as const)}</span>
              <span className="text-muted">{r.message}</span>
            </div>
          ))}
        </SettingsSection>
      )}

      <SettingsSection title={t('agent.skillSection')} description={t('agent.skillIntro')} plain>
        <div className="flex flex-wrap items-center gap-2">
          <Button variant="primary" size="sm" icon={<Sparkles size={13} />} onClick={installSkill} loading={installingSkill}>
            {t('agent.skillInstall')}
          </Button>
          <Button variant="secondary" size="sm" icon={<Copy size={12} />} onClick={copySkill}>
            {t('agent.skillCopy')}
          </Button>
          {skillInstalledPath && <span className="font-mono text-[11px] text-muted">{skillInstalledPath}</span>}
        </div>
      </SettingsSection>

      <SettingsSection title={t('agent.leases')}>
        {leases.length === 0 ? (
          <p className="py-2 text-xs text-muted">{t('agent.noLeases')}</p>
        ) : (
          <>
            {leases.map((l) => (
              <div key={l.id} className="flex min-h-[52px] items-center gap-3 py-2">
                <span className="flex h-8 w-8 shrink-0 items-center justify-center rounded-lg bg-surface-2 text-muted">
                  <Bot size={15} />
                </span>
                <div className="min-w-0 flex-1">
                  <div className="flex items-center gap-2 text-[13px] font-medium">
                    <span className="truncate">{l.label}</span>
                    <span className="rounded bg-surface-2 px-1.5 py-0.5 font-mono text-[10.5px] text-muted">
                      {l.slugs.join(', ')}
                    </span>
                  </div>
                  <div className="truncate font-mono text-[11px] text-faint">
                    {t('agent.expiresAt', { time: formatDateTime(l.expiresAt, lang) })}
                  </div>
                </div>
                <Button size="sm" variant="danger" icon={<Trash2 size={12} />} onClick={() => revoke(l.id)}>
                  {t('agent.revoke')}
                </Button>
              </div>
            ))}
            <div className="pt-3">
              <Button size="sm" variant="danger" onClick={revokeAll}>
                {t('agent.revokeAll')}
              </Button>
            </div>
          </>
        )}
      </SettingsSection>

      <SettingsSection title={t('agent.audit')}>
        {audit.length === 0 ? (
          <p className="py-2 text-xs text-muted">{t('agent.noAudit')}</p>
        ) : (
          <>
            <div className="space-y-1.5 pt-1">
              {audit.slice(0, 50).map((ev) => (
                <div key={ev.id} className="flex items-center justify-between gap-3 rounded-lg bg-surface-2 px-3 py-2 text-xs">
                  <div className="min-w-0 flex-1">
                    <div className="flex items-center gap-1.5">
                      <span className="font-mono font-semibold text-text">{ev.method}</span>
                      <span className="truncate font-mono text-text" title={ev.path}>
                        /p/{ev.slug}
                        {ev.path}
                      </span>
                    </div>
                    <div className="mt-0.5 truncate text-[11px] text-muted">
                      {ev.agentLabel} · {ev.upstreamHost || 'local'} · {formatDateTime(ev.timestamp, lang)}
                      {ev.reason ? ` · ${ev.reason}` : ''}
                    </div>
                  </div>
                  <StatusPill
                    tone={ev.decision === 'allowed' ? 'success' : ev.decision === 'blocked' ? 'danger' : 'warning'}
                  >
                    {ev.status} · {t(`agent.decision.${ev.decision}` as const)}
                  </StatusPill>
                </div>
              ))}
            </div>
            <div className="pt-3">
              <Button size="sm" variant="secondary" onClick={clearAudit}>
                {t('agent.clearAudit')}
              </Button>
            </div>
          </>
        )}
      </SettingsSection>

      <SettingsSection title={t('agent.mcpSection')} description={t('agent.mcpIntro')} plain>
        <div className="rounded-xl bg-surface-2 p-3">
          <pre className="overflow-x-auto font-mono text-[11px] leading-relaxed text-text">{mcpSnippet}</pre>
          <div className="mt-2.5 flex justify-end">
            <Button size="sm" variant="secondary" icon={<Copy size={12} />} onClick={() => copy(mcpSnippet, t('agent.mcpSection'))}>
              {t('common.copy')}
            </Button>
          </div>
        </div>
      </SettingsSection>
    </>
  );
}
