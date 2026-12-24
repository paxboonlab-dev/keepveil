import { ShieldAlert } from 'lucide-react';
import { useEffect, useState } from 'react';
import { api, onEvent } from '../api';
import { useToast } from '../hooks/useToast';
import { useT } from '../i18n';
import type { ActionApprovalRequest } from '../types';
import { errorMessage } from '../types';
import { Button, Modal, StatusPill } from './ui';

const TEMP_APPROVAL_SECONDS = 600;

function sameApprovalScope(a: ActionApprovalRequest, b: ActionApprovalRequest): boolean {
  return (
    a.slug.trim().toLowerCase() === b.slug.trim().toLowerCase() &&
    a.upstreamHost.trim().toLowerCase() === b.upstreamHost.trim().toLowerCase() &&
    a.method.trim().toUpperCase() === b.method.trim().toUpperCase()
  );
}

/** Listens for `agent:action-approval` when a credential has `writePolicy = ask`. */
export function ActionApprovalDialog() {
  const t = useT();
  const toast = useToast();
  const [queue, setQueue] = useState<ActionApprovalRequest[]>([]);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    const offReq = onEvent('agent:action-approval', (req) => {
      setQueue((q) => (q.some((item) => item.requestId === req.requestId) ? q : [...q, req]));
    });
    const offResolved = onEvent('agent:action-approval-resolved', (ids) => {
      if (ids.length === 0) return;
      const resolved = new Set(ids);
      setQueue((q) => q.filter((item) => !resolved.has(item.requestId)));
    });
    return () => {
      offReq();
      offResolved();
    };
  }, []);

  const current = queue[0];
  if (!current) return null;

  const respond = async (approve: boolean, rememberSeconds?: number) => {
    setBusy(true);
    try {
      await api.agentActionApprovalRespond({
        requestId: current.requestId,
        approve,
        rememberSeconds,
      });
    } catch (e) {
      toast(errorMessage(e), 'error');
    } finally {
      setBusy(false);
      setQueue((q) =>
        q.filter((item) => {
          if (item.requestId === current.requestId) return false;
          if (approve && rememberSeconds && sameApprovalScope(item, current)) return false;
          return true;
        }),
      );
    }
  };

  return (
    <Modal open onClose={() => respond(false)} width="max-w-[460px]" closeOnBackdrop={false}>
      <div className="flex items-start justify-between gap-3">
        <div className="flex min-w-0 items-start gap-3">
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
        {queue.length > 1 && (
          <span className="shrink-0">
            <StatusPill tone="neutral">{t('approval.queueCount', { n: queue.length - 1 })}</StatusPill>
          </span>
        )}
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
          <pre className="max-h-32 overflow-auto rounded-lg bg-surface p-2 font-mono text-[11px] leading-relaxed whitespace-pre-wrap break-words [overflow-wrap:anywhere] text-muted">
            {current.bodyPreview}
          </pre>
        )}
      </div>

      <p className="mt-2.5 text-[11px] leading-relaxed text-faint">
        {t('approval.scopeHint', {
          method: current.method,
          slug: current.slug,
          host: current.upstreamHost,
        })}
      </p>

      <div className="mt-4 flex flex-col gap-2">
        <div className="grid grid-cols-2 gap-2">
          <Button onClick={() => respond(false)} disabled={busy} className="h-9">
            {t('approval.deny')}
          </Button>
          <Button variant="primary" onClick={() => respond(true)} loading={busy} autoFocus className="h-9">
            {t('approval.approve')}
          </Button>
        </div>
        <Button
          variant="secondary"
          onClick={() => respond(true, TEMP_APPROVAL_SECONDS)}
          disabled={busy}
          className="h-9 w-full"
        >
          {t('approval.approveFor10m', { method: current.method })}
        </Button>
      </div>
    </Modal>
  );
}
