import { whileVisible } from '../../../ui/use-now';
import type { JSX } from 'preact';
import { useEffect, useMemo, useState } from 'preact/hooks';
import { Button, Empty, Fact, Notice, Status } from '../../../ui/Atoms';
import { SelectField } from '../../../ui/Select';
import { formatBytes, fmtRelative } from '../../../ui/format';
import { errMessage } from '../../../app/toast';
import { launchSessions } from '../../../launch/state';
import type { EnrichedInstance } from '../../../generated/EnrichedInstance';
import type { InstanceLogTailResponse } from '../../../generated/InstanceLogTailResponse';
import type { ResourceLoadState } from '../resources';
import {
  LOG_FILTER_LABELS,
  LOG_TAIL_POLL_MS,
  fetchLogTail,
  fetchSessionLog,
  isCompressedLogArchive,
  isCurrentLog,
  pickInitialLog,
  sortLogs,
} from '../logs';
import type { LogFilter } from '../logs';
import { openInstanceFolder } from '../instance-actions';
import { Pane, PaneBar } from '../components/pane';
import { LogLines } from '../components/log-line';

type LogsPaneProps = {
  inst: EnrichedInstance;
  resources: ResourceLoadState;
  processLive: boolean;
  onRefresh: () => void;
};

export function LogsPane(props: LogsPaneProps): JSX.Element {
  return <InstanceLogsPane key={props.inst.id} {...props} />;
}

function InstanceLogsPane({ inst, resources, processLive, onRefresh }: LogsPaneProps): JSX.Element {
  const logs = resources.data?.logs ?? [];
  const sessionId = launchSessions.value[inst.id]?.session_id;
  const sessionLog = sessionId ? `session:${sessionId}` : '';
  const [selection, setSelected] = useState<string>(sessionLog);
  const [filter, setFilter] = useState<LogFilter>('all');
  const [refreshRevision, setRefreshRevision] = useState(0);
  const [tail, setTail] = useState<{
    name?: string;
    status: 'idle' | 'loading' | 'ready' | 'error';
    data?: Pick<InstanceLogTailResponse, 'text' | 'truncated'> & { size?: number };
    error?: string;
  }>({ status: 'idle' });
  const sortedLogs = useMemo(() => sortLogs(logs), [logs]);
  const selected =
    (sessionLog && selection === sessionLog) || sortedLogs.some((log) => log.name === selection)
      ? selection
      : sessionLog || pickInitialLog(logs);
  const selectedEntry = sortedLogs.find((log) => log.name === selected);
  const sessionSelected = Boolean(sessionLog && selected === sessionLog);
  const isLive = processLive && (sessionSelected || isCurrentLog(selected));
  const selectedIsCompressedArchive = isCompressedLogArchive(selected);
  const currentTail = tail.name === selected ? tail : { status: 'loading' as const };
  const refresh = (): void => {
    setRefreshRevision((revision) => revision + 1);
    onRefresh();
  };

  useEffect(() => {
    if (sessionLog) setSelected(sessionLog);
  }, [sessionLog]);

  useEffect(() => {
    if (!selected || selectedIsCompressedArchive) {
      setTail({ status: 'idle' });
      return;
    }
    let alive = true;
    let inFlight = false;
    const isCurrent = (): boolean => alive && launchSessions.value[inst.id]?.session_id === sessionId;
    const load = (showLoading: boolean): void => {
      if (inFlight) return;
      inFlight = true;
      if (showLoading) {
        setTail({ status: 'loading', name: selected });
      }
      const request = sessionSelected && sessionId ? fetchSessionLog(sessionId) : fetchLogTail(inst.id, selected);
      void request
        .then((data) => {
          if (isCurrent()) setTail({ status: 'ready', name: selected, data });
        })
        .catch((err) => {
          if (isCurrent()) setTail({ status: 'error', name: selected, error: errMessage(err) });
        })
        .finally(() => {
          inFlight = false;
        });
    };
    let first = true;
    const refresh = (): void => {
      load(first);
      first = false;
    };
    const stop = sessionSelected || isLive ? whileVisible(refresh, LOG_TAIL_POLL_MS) : undefined;
    if (!stop) refresh();
    return () => {
      alive = false;
      stop?.();
    };
  }, [inst.id, isLive, selected, selectedIsCompressedArchive, refreshRevision, sessionId, sessionSelected]);

  const cut = currentTail.status === 'ready' && currentTail.data?.truncated;
  const empty = !sessionLog && logs.length === 0 && resources.status === 'ready';
  const openFolder = (): void => void openInstanceFolder(inst.id, 'logs');

  return (
    <Pane
      instanceId={inst.id}
      bar={
        !empty && (
          <PaneBar
            instanceId={inst.id}
            fact={
              <>
                {cut && <Fact title="Axial shows only the end of a long log">Last part</Fact>}
                {selectedEntry && (
                  <Fact>
                    {formatBytes(selectedEntry.size)}, {fmtRelative(selectedEntry.modified_at)}
                  </Fact>
                )}
              </>
            }
            onRefresh={refresh}
            onOpenFolder={openFolder}
          >
            <SelectField
              value={selected}
              onChange={setSelected}
              ariaLabel="Log file"
              options={[
                ...(sessionLog ? [{ value: sessionLog, label: 'Session output' }] : []),
                ...sortedLogs.map((log) => ({ value: log.name, label: log.name })),
              ]}
            />
            <SelectField
              ariaLabel="Filter log lines"
              value={filter}
              onChange={setFilter}
              options={(Object.keys(LOG_FILTER_LABELS) as LogFilter[]).map((item) => ({
                value: item,
                label: LOG_FILTER_LABELS[item],
              }))}
            />
          </PaneBar>
        )
      }
      state={!sessionSelected && resources}
      onRetry={refresh}
    >
      {empty ? (
        <Empty
          title="No logs yet"
          actions={
            <Button variant="secondary" icon="folder" onClick={openFolder}>
              Open folder
            </Button>
          }
        >
          Launch this instance and Minecraft log files will appear here.
        </Empty>
      ) : selectedIsCompressedArchive ? (
        <Empty
          title="This log is packed"
          actions={
            <Button variant="secondary" icon="folder" onClick={openFolder}>
              Open folder
            </Button>
          }
        >
          Minecraft packs its older logs. Unpack this one to read it.
        </Empty>
      ) : currentTail.status === 'loading' ? (
        <Status busy late>
          Loading log
        </Status>
      ) : currentTail.status === 'error' ? (
        <Notice tone="err" role="alert" title={currentTail.error} />
      ) : currentTail.status === 'ready' ? (
        <LogLines text={currentTail.data?.text ?? ''} filter={filter} />
      ) : null}
    </Pane>
  );
}
