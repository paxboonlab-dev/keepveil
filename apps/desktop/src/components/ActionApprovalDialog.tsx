import { ShieldAlert } from 'lucide-react';
import { useEffect, useState } from 'react';
import { api, onEvent } from '../api';
import { useToast } from '../hooks/useToast';
import { useT } from '../i18n';
import type { ActionApprovalRequest } from '../types';
import { errorMessage } from '../types';
import { Button, Modal, StatusPill } from './ui';

/** Listens for `agent:action-approval` when a credential has `writePolicy = ask`. */
export function ActionApprovalDialog() {
  const t = useT();
  const toast = useToast();
  const [queue, setQueue] = useState<ActionApprovalRequest[]>([]);
  const [busy, setBusy] = useState(false);

  useEffect(
    () =>
      onEvent('agent:action-approval', (req) => {
        setQueue((q) => [...q, req]);
      }),
    [],
  );

  const current = queue[0];
  if (!current) return null;

  const respond = async (approve: boolean) => {
    setBusy(true);
    try {
      await api.agentActionApprovalRespond({ requestId: current.requestId, approve });
    } catch (e) {
      toast(errorMessage(e), 'error');
    } finally {
      setBusy(false);
      setQueue((q) => q.slice(1));
    }
  };

  return (
    <Modal open onClose={() => respond(false)} width="max-w-[440px]" closeOnBackdrop={false}>
      <div className="flex items-start gap-3">
        <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl bg-warning-soft text-warning">
          <ShieldAlert size={18} />
        </div>
        <div className="min-w-0">
          <h3 className="text-[14px] font-semibold tracking-[-0.01em]">
            {t('approval.title', { client: current.agentLabel })}
          </h3>
          <p className="mt-1 text-xs leading-relaxed text-muted">
            {t('approval.body', { slug: current.slug, host: current.upstreamHost })}
          </p>
        </div>
      </div>

      <div className="mt-4 space-y-2 rounded-xl bg-surface-2 p-3 text-xs">
        <div className="flex items-center gap-2">
          <StatusPill tone="warning">{current.method}</StatusPill>
          <span className="truncate font-mono text-text" title={current.path}>
            /p/{current.slug}
            {current.path}
          </span>
        </div>
        {current.bodyPreview && (
          <pre className="max-h-32 overflow-auto rounded-lg bg-surface p-2 font-mono text-[11px] leading-relaxed whitespace-pre-wrap text-muted">
            {current.bodyPreview}
          </pre>
        )}
      </div>

      <div className="mt-5 grid grid-cols-2 gap-2">
        <Button onClick={() => respond(false)} disabled={busy} className="h-9">
          {t('approval.deny')}
        </Button>
        <Button variant="primary" onClick={() => respond(true)} loading={busy} autoFocus className="h-9">
          {t('approval.approve')}
        </Button>
      </div>
    </Modal>
  );
}
