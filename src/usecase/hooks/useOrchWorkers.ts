import type { RunDetail } from '~/domain/interfaces/orch.interface';

import React from 'react';

import { watchOrchEvents } from '~/adapter/ui/ui.client';
import { showRun, workerRead } from '~/adapter/orch/orch.client';
import { workerRows } from '~/usecase/util/orchWorkers';
import { useOrchCoordinator } from '~/usecase/hooks/useOrchCoordinator';

const SCREEN_POLL_MS = 1000;
const SCREEN_LINES = 60;

// The tasks of the open runs this terminal coordinates. Read only while `enabled`; the last rows stay meanwhile.
export const useOrchWorkers = (tileId: string, enabled: boolean) => {
  const runIds = useOrchCoordinator(tileId)
    .allRuns.filter((r) => r.run.coordinatorTile === tileId && (r.run.status === 'active' || r.run.status === 'paused'))
    .map((r) => r.run.id)
    .join(' ');
  const [details, setDetails] = React.useState<RunDetail[]>([]);

  React.useEffect(() => {
    if (!runIds) return setDetails([]);
    if (!enabled) return;
    const ids = runIds.split(' ');
    let alive = true;
    const load = () => {
      Promise.all(ids.map((id) => showRun(id).then(({ ok: _ok, ...d }) => d as RunDetail)))
        .then((d) => alive && setDetails(d))
        .catch(() => {});
    };
    load();
    const unsub = watchOrchEvents((changed) => {
      if (!changed || ids.includes(changed)) load();
    }, load);
    return () => {
      alive = false;
      unsub();
    };
  }, [runIds, enabled]);

  return React.useMemo(() => workerRows(details), [details]);
};

// The live screen of a worker's terminal; nothing is read without a dispatch.
export const useWorkerScreen = (runId: string, dispatchId: string | undefined) => {
  const [text, setText] = React.useState('');

  React.useEffect(() => {
    if (!dispatchId) return;
    let alive = true;
    const load = () => {
      workerRead(runId, dispatchId, SCREEN_LINES)
        .then((t) => alive && setText(t.trimEnd()))
        .catch(() => {});
    };
    load();
    const timer = window.setInterval(load, SCREEN_POLL_MS);
    return () => {
      alive = false;
      window.clearInterval(timer);
    };
  }, [runId, dispatchId]);

  return text;
};
