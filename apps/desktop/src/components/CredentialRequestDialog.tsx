import { Bot, ShieldAlert } from 'lucide-react';
import { useEffect, useState } from 'react';
import { api, onEvent } from '../api';
import { useToast } from '../hooks/useToast';
import { useVault } from '../hooks/VaultContext';
import { useT } from '../i18n';
import { emptyItem } from '../lib/utils';
import type { CredentialRequest, Field, Item } from '../types';
import { errorMessage } from '../types';
import { Button, ErrorText, FieldLabel, Input, Modal, PasswordInput, Select } from './ui';

interface DraftState {
  title: string;
  slug: string;
  baseUrl: string;
  allowedHosts: string;
  allowedMethods: string;
  writePolicy: 'allow' | 'ask' | 'deny';
  authType: CredentialRequest['authType'];
  authParam: string;
  tokenUrl: string;
  tokenBodyTemplate: string;
  tokenJsonPath: string;
  tokenExpiryPath: string;
  envVar: string;
  baseUrlEnvVar: string;
  secret: string;
  notes: string;
  publicFields: Array<{ name: string; value: string; placeholder: string }>;
}

function draftFromReq(req: CredentialRequest): DraftState {
  return {
    title: req.title,
    slug: req.slug,
    baseUrl: req.baseUrl,
    allowedHosts: req.allowedHosts.join(', '),
    allowedMethods: (req.allowedMethods ?? []).join(', '),
    writePolicy: req.writePolicy ?? 'allow',
    authType: req.authType,
    authParam: req.authParam,
    tokenUrl: req.tokenUrl ?? '',
    tokenBodyTemplate: req.tokenBodyTemplate ?? '',
    tokenJsonPath: req.tokenJsonPath ?? '',
    tokenExpiryPath: req.tokenExpiryPath ?? '',
    envVar: req.envVar,
    baseUrlEnvVar: req.baseUrlEnvVar,
    secret: '',
    notes: req.notes,
    publicFields: req.publicFields.map((f) => ({ ...f })),
  };
}

/** Listens for `agent:credential-request` and lets the user review hosts & paste only the secret. */
export function CredentialRequestDialog() {
  const t = useT();
  const toast = useToast();
  const { refreshItems } = useVault();
  const [queue, setQueue] = useState<CredentialRequest[]>([]);
  const [draft, setDraft] = useState<DraftState | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');

  useEffect(
    () =>
      onEvent('agent:credential-request', (req) => {
        setQueue((q) => [...q, req]);
      }),
    [],
  );

  const current = queue[0];
  useEffect(() => {
    setDraft(current ? draftFromReq(current) : null);
    setError('');
  }, [current]);

  if (!current || !draft) return null;

  const deny = async () => {
    setBusy(true);
    try {
      await api.agentCredentialRequestRespond({ requestId: current.requestId, approve: false });
    } catch (e) {
      toast(errorMessage(e), 'error');
    } finally {
      setBusy(false);
      setQueue((q) => q.slice(1));
    }
  };

  const approve = async () => {
    if (!draft.secret.trim()) {
      setError(t('credReq.secretRequired'));
      return;
    }
    setBusy(true);
    setError('');
    try {
      const baseItem = emptyItem('api');
      const fields: Field[] = [
        { name: 'slug', value: draft.slug.trim(), protected: false },
        { name: 'baseUrl', value: draft.baseUrl.trim(), protected: false },
        { name: 'allowedHosts', value: draft.allowedHosts.trim(), protected: false },
        { name: 'allowedMethods', value: draft.allowedMethods.trim(), protected: false },
        { name: 'writePolicy', value: draft.writePolicy, protected: false },
        { name: 'authType', value: draft.authType, protected: false },
        { name: 'authParam', value: draft.authParam.trim(), protected: false },
        { name: 'tokenUrl', value: draft.tokenUrl.trim(), protected: false },
        { name: 'tokenBodyTemplate', value: draft.tokenBodyTemplate, protected: false },
        { name: 'tokenJsonPath', value: draft.tokenJsonPath.trim(), protected: false },
        { name: 'tokenExpiryPath', value: draft.tokenExpiryPath.trim(), protected: false },
        { name: 'envVar', value: draft.envVar.trim(), protected: false },
        { name: 'baseUrlEnvVar', value: draft.baseUrlEnvVar.trim(), protected: false },
        { name: 'agentExposed', value: 'true', protected: false },
        { name: 'secret', value: draft.secret, protected: true },
        ...draft.publicFields
          .filter((f) => f.name.trim())
          .map((f) => ({ name: f.name.trim(), value: f.value.trim(), protected: false })),
      ];
      const item: Item = {
        ...baseItem,
        title: draft.title.trim() || current.title,
        notes: draft.notes,
        fields,
      };
      await api.agentCredentialRequestRespond({ requestId: current.requestId, approve: true, item });
      await refreshItems();
      toast(t('editor.saved'), 'success');
      setQueue((q) => q.slice(1));
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal open onClose={deny} width="max-w-[480px]" closeOnBackdrop={false}>
      <form
        onSubmit={(e) => {
          e.preventDefault();
          approve();
        }}
      >
        <div className="flex items-start gap-3">
          <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl bg-accent-soft text-accent">
            <Bot size={18} />
          </div>
          <div className="min-w-0">
            <h3 className="text-[14px] font-semibold tracking-[-0.01em]">
              {t('credReq.title', { client: current.clientName, name: draft.title })}
            </h3>
            {current.reason && <p className="mt-1 text-xs leading-relaxed text-muted">{current.reason}</p>}
          </div>
        </div>

        <div className="mt-4 flex items-start gap-2 rounded-xl bg-warning-soft px-3.5 py-2.5 text-xs text-text">
          <ShieldAlert size={15} className="mt-0.5 shrink-0 text-warning" />
          <div className="min-w-0">
            <div className="font-medium">{t('credReq.hostWarning')}</div>
            <div className="mt-0.5 truncate font-mono text-[11px] text-muted">
              {draft.allowedHosts || draft.baseUrl}
            </div>
          </div>
        </div>

        <div className="mt-4 max-h-[340px] space-y-3 overflow-y-auto pr-1">
          <div>
            <FieldLabel className="text-[11px]">{t('api.secret')}</FieldLabel>
            <PasswordInput
              autoFocus
              value={draft.secret}
              onChange={(e) => setDraft({ ...draft, secret: e.target.value })}
              placeholder={t('credReq.secretPlaceholder')}
              className="font-mono text-xs"
            />
            <p className="mt-1 text-[11px] text-muted">{t('credReq.secretNeverLeaves')}</p>
          </div>

          {draft.publicFields.map((pf, idx) => (
            <div key={pf.name}>
              <FieldLabel className="text-[11px]" hint={t('credReq.publicHint')}>
                {pf.name}
              </FieldLabel>
              <Input
                value={pf.value}
                placeholder={pf.placeholder}
                onChange={(e) =>
                  setDraft({
                    ...draft,
                    publicFields: draft.publicFields.map((x, j) => (j === idx ? { ...x, value: e.target.value } : x)),
                  })
                }
                className="font-mono text-xs"
                spellCheck={false}
              />
            </div>
          ))}

          <div className="grid grid-cols-2 gap-2.5">
            <div>
              <FieldLabel className="text-[11px]">{t('api.slug')}</FieldLabel>
              <Input
                value={draft.slug}
                onChange={(e) => setDraft({ ...draft, slug: e.target.value })}
                className="font-mono text-xs"
                spellCheck={false}
              />
            </div>
            <div>
              <FieldLabel className="text-[11px]">{t('api.authType')}</FieldLabel>
              <Select
                value={draft.authType}
                onChange={(e) => setDraft({ ...draft, authType: e.target.value as DraftState['authType'] })}
              >
                <option value="bearer">{t('api.authType.bearer')}</option>
                <option value="header">{t('api.authType.header')}</option>
                <option value="query">{t('api.authType.query')}</option>
                <option value="basic">{t('api.authType.basic')}</option>
                <option value="token_exchange">{t('api.authType.token_exchange')}</option>
                <option value="phantom">{t('api.authType.phantom')}</option>
              </Select>
            </div>
          </div>

          <div className="grid grid-cols-2 gap-2.5">
            <div>
              <FieldLabel className="text-[11px]">{t('api.writePolicy')}</FieldLabel>
              <Select
                value={draft.writePolicy}
                onChange={(e) => setDraft({ ...draft, writePolicy: e.target.value as DraftState['writePolicy'] })}
              >
                <option value="allow">{t('api.writePolicy.allow')}</option>
                <option value="ask">{t('api.writePolicy.ask')}</option>
                <option value="deny">{t('api.writePolicy.deny')}</option>
              </Select>
            </div>
            <div>
              <FieldLabel className="text-[11px]">{t('api.allowedMethods')}</FieldLabel>
              <Input
                value={draft.allowedMethods}
                onChange={(e) => setDraft({ ...draft, allowedMethods: e.target.value })}
                placeholder="GET,HEAD,POST"
                className="font-mono text-xs"
                spellCheck={false}
              />
            </div>
          </div>

          <div>
            <FieldLabel className="text-[11px]">{t('api.baseUrl')}</FieldLabel>
            <Input
              value={draft.baseUrl}
              onChange={(e) => setDraft({ ...draft, baseUrl: e.target.value })}
              className="font-mono text-xs"
              spellCheck={false}
            />
          </div>

          <div>
            <FieldLabel className="text-[11px]">{t('api.allowedHosts')}</FieldLabel>
            <Input
              value={draft.allowedHosts}
              onChange={(e) => setDraft({ ...draft, allowedHosts: e.target.value })}
              className="font-mono text-xs"
              spellCheck={false}
            />
          </div>
        </div>

        {error && <ErrorText>{error}</ErrorText>}

        <div className="mt-5 grid grid-cols-2 gap-2">
          <Button onClick={deny} disabled={busy} className="h-9">
            {t('credReq.deny')}
          </Button>
          <Button variant="primary" type="submit" loading={busy} className="h-9">
            {t('credReq.approve')}
          </Button>
        </div>
      </form>
    </Modal>
  );
}
